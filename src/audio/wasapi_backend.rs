//! Windows WASAPI backend: real endpoint enumeration + event-driven render worker.
//!
//! Mixer state reaches the worker lock-free over an `rtrb` SPSC ring; the worker
//! never touches a mutex on the audio path. The A1 (Monitor) device plays the
//! auditioned bus (`monitor_output_mix`) and clocks the loop; A2/A3/B1/B2 and
//! custom mixes with their own `output_device_id` get non-blocking secondary
//! streams. Every channel owns a capture slot bound to its `AudioSource` (mic,
//! endpoint loopback, process loopback); a new state from the ring hot-rebinds
//! changed sources and outputs without restarting the stream.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use tokio::sync::watch;
use uuid::Uuid;

use crate::domain::models::{
    AudioAppInfo, AudioDeviceInfo, AudioEngineConfig, AudioEngineStatus, AuditionTarget, BananaBus,
    ChannelId, ChannelKind, DualOutputMode, EndpointAppSession, MasterBusState, MeterReading,
    MeterSnapshot, MixId, MixKind, MixerState, OutputBus, RecorderStatus, RecordingSource,
    SoundPad, SpectrumData, WavBitDepth,
};
use crate::domain::ports::AudioBackend;
use crate::error::{AudioristError, Result};

use super::app_discovery;
use super::app_routing;
use super::elgato;
use super::extras::BackendExtras;
use super::mixer_engine::AudioMixerEngine;
use super::mock::MockAudioBackend;
use super::recorder::RecorderController;

fn inactive_snapshot() -> MeterSnapshot {
    MeterSnapshot {
        timestamp_ms: 0,
        active: false,
        channels: Vec::new(),
        monitor_master: Default::default(),
        stream_master: Default::default(),
        custom_mix_meters: Vec::new(),
        master_spectrum: SpectrumData::default(),
        selected_spectrum: SpectrumData::default(),
    }
}

/// Suppresses watch/UI/WS wakeups when readings stay silent or shift below visible resolution.
#[cfg(any(windows, test))]
const METER_FLOOR_DB: f32 = -60.0;
#[cfg(any(windows, test))]
const METER_DB_EPSILON: f32 = 0.15;
#[cfg(any(windows, test))]
const GR_DB_EPSILON: f32 = 0.25;
#[cfg(any(windows, test))]
const SPECTRUM_GATE_FLOOR_DB: f32 = -64.0;
#[cfg(any(windows, test))]
const SPECTRUM_DB_EPSILON: f32 = 0.30;

#[cfg(any(windows, test))]
fn reading_changed(a: &MeterReading, b: &MeterReading) -> bool {
    if a.clipping != b.clipping || a.gate_open != b.gate_open {
        return true;
    }
    let db_diff =
        |x: f32, y: f32| (x.max(METER_FLOOR_DB) - y.max(METER_FLOOR_DB)).abs() >= METER_DB_EPSILON;
    db_diff(a.peak_left_db, b.peak_left_db)
        || db_diff(a.peak_right_db, b.peak_right_db)
        || db_diff(a.rms_left_db, b.rms_left_db)
        || db_diff(a.rms_right_db, b.rms_right_db)
        || (a.comp_gain_reduction_db - b.comp_gain_reduction_db).abs() >= GR_DB_EPSILON
}

#[cfg(any(windows, test))]
fn spectrum_changed(a: &SpectrumData, b: &SpectrumData) -> bool {
    let diff = |x: f32, y: f32| {
        (x.max(SPECTRUM_GATE_FLOOR_DB) - y.max(SPECTRUM_GATE_FLOOR_DB)).abs() >= SPECTRUM_DB_EPSILON
    };
    a.bands_db
        .iter()
        .zip(&b.bands_db)
        .any(|(&x, &y)| diff(x, y))
        || a.peaks_db
            .iter()
            .zip(&b.peaks_db)
            .any(|(&x, &y)| diff(x, y))
}

#[cfg(any(windows, test))]
fn meters_changed(prev: &MeterSnapshot, next: &MeterSnapshot) -> bool {
    prev.active != next.active
        || prev.channels.len() != next.channels.len()
        || prev.custom_mix_meters.len() != next.custom_mix_meters.len()
        || reading_changed(&prev.monitor_master, &next.monitor_master)
        || reading_changed(&prev.stream_master, &next.stream_master)
        || spectrum_changed(&prev.master_spectrum, &next.master_spectrum)
        || spectrum_changed(&prev.selected_spectrum, &next.selected_spectrum)
        || prev
            .channels
            .iter()
            .zip(&next.channels)
            .any(|(p, n)| p.channel_id != n.channel_id || reading_changed(&p.reading, &n.reading))
        || prev
            .custom_mix_meters
            .iter()
            .zip(&next.custom_mix_meters)
            .any(|(p, n)| p.mix_id != n.mix_id || reading_changed(&p.reading, &n.reading))
}

/// Jitter-buffer pre-fill & click-free fractional ASRC drift controller for asynchronous
/// USB capture & software loopback clocks.
#[cfg(any(windows, test))]
struct JitterQueue {
    l: std::collections::VecDeque<f32>,
    r: std::collections::VecDeque<f32>,
    primed: bool,
    had_underrun: bool,
    /// Last popped input sample (coordinate `0.0`); `l[0]/r[0]` sits at coordinate `1.0`.
    prev_l: f32,
    prev_r: f32,
    /// Fractional interpolation offset in `[0.0, 1.0)`. `0.0` emits exact `prev`.
    phase: f64,
    /// Exponentially smoothed queue depth so 10 ms capture packet bursts never trigger pitch wobble.
    avg_len: f32,
    /// Last emitted output sample (used for smooth underrun decay and click-free fade-in).
    last_l: f32,
    last_r: f32,
    /// Remaining samples in the 32-sample smooth crossfade after recovering from an underrun.
    fade_in_rem: u16,
    fade_from_l: f32,
    fade_from_r: f32,
}

#[cfg(any(windows, test))]
impl JitterQueue {
    fn empty() -> Self {
        Self {
            l: std::collections::VecDeque::new(),
            r: std::collections::VecDeque::new(),
            primed: false,
            had_underrun: false,
            prev_l: 0.0,
            prev_r: 0.0,
            phase: 0.0,
            avg_len: 0.0,
            last_l: 0.0,
            last_r: 0.0,
            fade_in_rem: 0,
            fade_from_l: 0.0,
            fade_from_r: 0.0,
        }
    }

    #[cfg(test)]
    fn with_capacity(cap: usize) -> Self {
        let mut q = Self::empty();
        q.ensure_capacity(cap);
        q
    }

    fn ensure_capacity(&mut self, cap: usize) {
        if self.l.capacity() < cap {
            self.l.reserve(cap.saturating_sub(self.l.len()));
        }
        if self.r.capacity() < cap {
            self.r.reserve(cap.saturating_sub(self.r.len()));
        }
    }

    fn clear(&mut self) {
        self.l.clear();
        self.r.clear();
        self.primed = false;
        self.had_underrun = false;
        self.prev_l = 0.0;
        self.prev_r = 0.0;
        self.phase = 0.0;
        self.avg_len = 0.0;
        self.last_l = 0.0;
        self.last_r = 0.0;
        self.fade_in_rem = 0;
        self.fade_from_l = 0.0;
        self.fade_from_r = 0.0;
    }

    fn release(&mut self) {
        self.clear();
        self.l.shrink_to_fit();
        self.r.shrink_to_fit();
    }

    #[inline]
    fn is_settled_silent(&self) -> bool {
        self.l.is_empty()
            && self.r.is_empty()
            && self.last_l == 0.0
            && self.last_r == 0.0
            && !self.primed
            && self.fade_in_rem == 0
    }

    #[inline]
    fn decay_step(&mut self) -> (f32, f32) {
        self.last_l *= 0.94;
        self.last_r *= 0.94;
        if self.last_l.abs() < 1e-6 {
            self.last_l = 0.0;
        }
        if self.last_r.abs() < 1e-6 {
            self.last_r = 0.0;
        }
        (self.last_l, self.last_r)
    }

    /// Pops `dst_l.len()` frames with smooth pre-fill cushion, click-free underrun decay &
    /// recovery fade-in, continuous fractional ASRC drift control, and 32-sample crossfade
    /// trim on severe stall overflows.
    #[cfg(test)]
    fn pop_into(&mut self, dst_l: &mut [f32], dst_r: &mut [f32], target: usize) {
        let target = target.max(32);
        self.pop_into_with_limit(dst_l, dst_r, target, target.saturating_mul(3));
    }

    /// Configurable-cushion variant used by USB mics, software loopbacks, and low-latency
    /// karaoke monitoring. Zero raw sample drops: normal clock drift is absorbed via smooth
    /// fractional linear interpolation (±0.5% max) with a bit-exact unity deadband.
    fn pop_into_with_limit(
        &mut self,
        dst_l: &mut [f32],
        dst_r: &mut [f32],
        target: usize,
        overflow_limit: usize,
    ) {
        let n = dst_l.len().min(dst_r.len());
        if n == 0 {
            return;
        }
        let target = target.max(32);
        let overflow_limit = overflow_limit.max(target.saturating_add(n.saturating_mul(2)));
        let mut len = self.l.len().min(self.r.len());
        if len > overflow_limit {
            let drop_count = len - target;
            let xfade = 32usize.min(target).min(drop_count);
            for k in 0..xfade {
                let t = k as f32 / xfade as f32;
                let old_l = self.l[k];
                let old_r = self.r[k];
                let new_l = self.l[drop_count + k];
                let new_r = self.r[drop_count + k];
                self.l[drop_count + k] = old_l * (1.0 - t) + new_l * t;
                self.r[drop_count + k] = old_r * (1.0 - t) + new_r * t;
            }
            self.l.drain(..drop_count);
            self.r.drain(..drop_count);
            len = self.l.len().min(self.r.len());
            self.avg_len = len as f32;
            self.phase = 0.0;
        }

        if !self.primed {
            if len >= target {
                self.primed = true;
                self.avg_len = len as f32;
                self.phase = 0.0;
                if self.had_underrun || self.last_l.abs() > 1e-5 || self.last_r.abs() > 1e-5 {
                    self.fade_in_rem = 32;
                    self.fade_from_l = self.last_l;
                    self.fade_from_r = self.last_r;
                }
                self.had_underrun = false;
            } else {
                for (dl, dr) in dst_l[..n].iter_mut().zip(&mut dst_r[..n]) {
                    let (l, r) = self.decay_step();
                    *dl = l;
                    *dr = r;
                }
                return;
            }
        }

        // Smooth queue depth so 10 ms loopback packet arrivals do not jitter pitch.
        self.avg_len = self.avg_len * 0.92 + (len as f32) * 0.08;
        let deadband = (target / 2).max(n) as f32;
        let err = self.avg_len - target as f32;
        let step: f64 = if err > deadband {
            let excess = f64::from(err - deadband);
            (1.0 + excess * 0.000_012).clamp(1.000_05, 1.005)
        } else if err < -deadband {
            let deficit = f64::from(-deadband - err);
            (1.0 - deficit * 0.000_012).clamp(0.995, 0.999_95)
        } else {
            if self.phase < 1e-4 {
                self.phase = 0.0;
            }
            1.0
        };

        // Fast bit-exact unity path when clocks match within deadband.
        if (step - 1.0).abs() < 1e-9 && self.phase == 0.0 && self.fade_in_rem == 0 {
            for (dl, dr) in dst_l[..n].iter_mut().zip(&mut dst_r[..n]) {
                match (self.l.pop_front(), self.r.pop_front()) {
                    (Some(sl), Some(sr)) => {
                        self.prev_l = sl;
                        self.prev_r = sr;
                        self.last_l = sl;
                        self.last_r = sr;
                        *dl = sl;
                        *dr = sr;
                    }
                    _ => {
                        self.primed = false;
                        self.had_underrun = true;
                        let (l, r) = self.decay_step();
                        *dl = l;
                        *dr = r;
                    }
                }
            }
            return;
        }

        // Continuous fractional-interpolation ASRC + smooth recovery fade-in.
        for (dl, dr) in dst_l[..n].iter_mut().zip(&mut dst_r[..n]) {
            if !self.primed {
                let (l, r) = self.decay_step();
                *dl = l;
                *dr = r;
                continue;
            }
            let mut underran = false;
            self.phase += step;
            while self.phase >= 1.0 {
                match (self.l.pop_front(), self.r.pop_front()) {
                    (Some(sl), Some(sr)) => {
                        self.prev_l = sl;
                        self.prev_r = sr;
                        self.phase -= 1.0;
                    }
                    _ => {
                        underran = true;
                        break;
                    }
                }
            }
            if underran {
                self.primed = false;
                self.had_underrun = true;
                self.phase = 0.0;
                self.fade_in_rem = 0;
                let (l, r) = self.decay_step();
                *dl = l;
                *dr = r;
                continue;
            }
            let frac = self.phase as f32;
            let (mut ol, mut or) = if frac > 0.0 {
                if let (Some(&nl), Some(&nr)) = (self.l.front(), self.r.front()) {
                    (
                        self.prev_l + (nl - self.prev_l) * frac,
                        self.prev_r + (nr - self.prev_r) * frac,
                    )
                } else {
                    (self.prev_l, self.prev_r)
                }
            } else {
                (self.prev_l, self.prev_r)
            };
            if self.fade_in_rem > 0 {
                let done = 32.0 - f32::from(self.fade_in_rem);
                let t = (done / 32.0).clamp(0.0, 1.0);
                ol = self.fade_from_l * (1.0 - t) + ol * t;
                or = self.fade_from_r * (1.0 - t) + or * t;
                self.fade_in_rem -= 1;
            }
            self.last_l = ol;
            self.last_r = or;
            *dl = ol;
            *dr = or;
        }
    }
}

/// Lock-free / control-rate runtime telemetry shared from the WASAPI render thread.
#[derive(Default)]
struct EngineTelemetry {
    exclusive_active: AtomicBool,
    virtual_mic_isolated: AtomicBool,
    output_format: Mutex<String>,
}

impl EngineTelemetry {
    fn set_primary(&self, format_label: &str, exclusive: bool) {
        self.exclusive_active.store(exclusive, Ordering::Relaxed);
        if let Ok(mut slot) = self.output_format.lock() {
            *slot = if exclusive {
                format!("{format_label} Exclusive")
            } else {
                format!("{format_label} Shared")
            };
        }
    }

    fn set_virtual_mic_isolated(&self, isolated: bool) {
        self.virtual_mic_isolated.store(isolated, Ordering::Relaxed);
    }
}

#[cfg(any(windows, test))]
const HUNG_CLOCK_TIMEOUT_LIMIT: u32 = 15;
#[cfg(any(windows, test))]
const INITIAL_RECONNECT_BACKOFF_MS: u64 = 250;
#[cfg(any(windows, test))]
const MAX_RECONNECT_BACKOFF_MS: u64 = 2_000;

#[cfg(any(windows, test))]
fn next_reconnect_backoff_ms(current_ms: u64) -> u64 {
    current_ms
        .max(INITIAL_RECONNECT_BACKOFF_MS)
        .saturating_mul(2)
        .min(MAX_RECONNECT_BACKOFF_MS)
}

#[cfg(any(windows, test))]
fn wait_backoff_or_stop(
    stop: &AtomicBool,
    stop_notify: &(Mutex<bool>, std::sync::Condvar),
    duration: std::time::Duration,
) -> bool {
    if stop.load(Ordering::SeqCst) {
        return true;
    }
    let (lock, cvar) = stop_notify;
    let mut stopped = lock.lock().unwrap_or_else(|e| e.into_inner());
    let deadline = std::time::Instant::now() + duration;
    while !*stopped && !stop.load(Ordering::SeqCst) {
        let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        let (guard, wait_res) = cvar
            .wait_timeout(stopped, remaining)
            .unwrap_or_else(|e| e.into_inner());
        stopped = guard;
        if wait_res.timed_out() {
            break;
        }
    }
    *stopped || stop.load(Ordering::SeqCst)
}

/// WASAPI-backed `AudioBackend`. On non-Windows targets it enumerates nothing
/// and `start` fails cleanly (see `create_audio_backend` fallback).
pub struct WasapiAudioBackend {
    meter_tx: watch::Sender<MeterSnapshot>,
    producer: Mutex<Option<rtrb::Producer<MixerState>>>,
    cached_state: Arc<Mutex<Option<MixerState>>>,
    config: Mutex<AudioEngineConfig>,
    running: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    stop_notify: Arc<(Mutex<bool>, std::sync::Condvar)>,
    xrun_count: Arc<AtomicU64>,
    reconnect_count: Arc<AtomicU64>,
    eco_mode: Arc<AtomicBool>,
    ui_hidden: Arc<AtomicBool>,
    telemetry: Arc<EngineTelemetry>,
    thread: Mutex<Option<JoinHandle<()>>>,
    recorder: Arc<RecorderController>,
    extras: Arc<BackendExtras>,
}

impl Default for WasapiAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WasapiAudioBackend {
    fn drop(&mut self) {
        self.signal_stop();
        if let Ok(mut slot) = self.thread.lock() {
            if let Some(handle) = slot.take() {
                let _ = handle.join();
            }
        }
    }
}

impl WasapiAudioBackend {
    pub fn new() -> Self {
        let (meter_tx, _rx) = watch::channel(inactive_snapshot());
        Self {
            meter_tx,
            producer: Mutex::new(None),
            cached_state: Arc::new(Mutex::new(None)),
            config: Mutex::new(AudioEngineConfig::default()),
            running: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            stop_notify: Arc::new((Mutex::new(false), std::sync::Condvar::new())),
            xrun_count: Arc::new(AtomicU64::new(0)),
            reconnect_count: Arc::new(AtomicU64::new(0)),
            eco_mode: Arc::new(AtomicBool::new(false)),
            ui_hidden: Arc::new(AtomicBool::new(false)),
            telemetry: Arc::new(EngineTelemetry::default()),
            thread: Mutex::new(None),
            recorder: Arc::new(RecorderController::new()),
            extras: Arc::new(BackendExtras::new(&AudioEngineConfig::default())),
        }
    }

    /// Validates that a WASAPI enumerator can be created on this machine.
    pub fn try_new() -> Result<Self> {
        if !wasapi_available() {
            return Err(AudioristError::AudioBackend(
                "WASAPI device enumeration unavailable".to_owned(),
            ));
        }
        Ok(Self::new())
    }

    pub fn xrun_count(&self) -> u64 {
        self.xrun_count.load(Ordering::Relaxed)
    }

    pub fn reconnect_count(&self) -> u64 {
        self.reconnect_count.load(Ordering::Relaxed)
    }

    fn signal_stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let mut stopped = self.stop_notify.0.lock().unwrap_or_else(|e| e.into_inner());
        *stopped = true;
        self.stop_notify.1.notify_all();
    }

    fn join_thread(&self) {
        self.signal_stop();
        if let Ok(mut slot) = self.thread.lock() {
            if let Some(handle) = slot.take() {
                let _ = handle.join();
            }
        }
        self.running.store(false, Ordering::SeqCst);
    }

    fn spawn_worker(&self, config: AudioEngineConfig, state: MixerState) -> Result<()> {
        self.join_thread();
        let (producer, consumer) = rtrb::RingBuffer::new(8);
        if let Ok(mut slot) = self.producer.lock() {
            *slot = Some(producer);
        }
        self.stop_flag.store(false, Ordering::SeqCst);
        {
            let mut stopped = self.stop_notify.0.lock().unwrap_or_else(|e| e.into_inner());
            *stopped = false;
        }
        let stop = Arc::clone(&self.stop_flag);
        let stop_notify = Arc::clone(&self.stop_notify);
        let running = Arc::clone(&self.running);
        let xrun = Arc::clone(&self.xrun_count);
        let reconnect_count = Arc::clone(&self.reconnect_count);
        let cached_state = Arc::clone(&self.cached_state);
        let eco_mode = Arc::clone(&self.eco_mode);
        let ui_hidden = Arc::clone(&self.ui_hidden);
        let telemetry = Arc::clone(&self.telemetry);
        let meter_tx = self.meter_tx.clone();
        let recorder = Arc::clone(&self.recorder);
        let extras = Arc::clone(&self.extras);
        running.store(true, Ordering::SeqCst);
        let (init_tx, init_rx) = std::sync::mpsc::channel::<std::result::Result<(), String>>();
        let handle = std::thread::Builder::new()
            .name("audiorist-wasapi-rt".to_owned())
            .spawn(move || {
                worker_main(
                    consumer,
                    config,
                    state,
                    stop,
                    stop_notify,
                    running,
                    xrun,
                    reconnect_count,
                    cached_state,
                    eco_mode,
                    ui_hidden,
                    telemetry,
                    meter_tx,
                    init_tx,
                    recorder,
                    extras,
                );
            })
            .map_err(|e| {
                AudioristError::AudioBackend(format!("failed to spawn WASAPI thread: {e}"))
            })?;
        if let Ok(mut slot) = self.thread.lock() {
            *slot = Some(handle);
        }
        match init_rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(msg)) => {
                self.join_thread();
                Err(AudioristError::AudioBackend(msg))
            }
            Err(_) => {
                self.join_thread();
                Err(AudioristError::AudioBackend(
                    "WASAPI worker initialization timed out".to_owned(),
                ))
            }
        }
    }
}

impl AudioBackend for WasapiAudioBackend {
    fn backend_name(&self) -> &'static str {
        "wasapi"
    }

    fn list_devices(&self) -> Result<Vec<AudioDeviceInfo>> {
        Ok(list_devices_impl())
    }

    fn list_audio_apps(&self) -> Result<Vec<AudioAppInfo>> {
        Ok(super::app_discovery::list_audio_apps())
    }

    fn list_endpoint_app_sessions(&self) -> Result<Vec<EndpointAppSession>> {
        Ok(super::app_discovery::list_endpoint_app_sessions())
    }

    fn set_app_session_volume(
        &self,
        endpoint_id: &str,
        process_name: &str,
        pid: Option<u32>,
        volume: f32,
    ) -> Result<()> {
        super::app_discovery::set_app_session_volume(endpoint_id, process_name, pid, volume)
    }

    fn set_app_session_mute(
        &self,
        endpoint_id: &str,
        process_name: &str,
        pid: Option<u32>,
        muted: bool,
    ) -> Result<()> {
        super::app_discovery::set_app_session_mute(endpoint_id, process_name, pid, muted)
    }

    fn start(&self, config: &AudioEngineConfig, initial_state: &MixerState) -> Result<()> {
        self.extras.set_format(config)?;
        self.extras.sync_state(initial_state)?;
        if let Ok(mut slot) = self.config.lock() {
            *slot = *config;
        }
        if let Ok(mut slot) = self.cached_state.lock() {
            *slot = Some(initial_state.clone());
        }
        self.spawn_worker(*config, initial_state.clone())
    }

    fn stop(&self) -> Result<()> {
        self.join_thread();
        self.meter_tx.send_replace(inactive_snapshot());
        Ok(())
    }

    fn reconfigure(&self, config: &AudioEngineConfig, state: &MixerState) -> Result<()> {
        self.extras.set_format(config)?;
        self.extras.sync_state(state)?;
        let was_running = self.running.load(Ordering::SeqCst);
        if let Ok(mut slot) = self.config.lock() {
            *slot = *config;
        }
        if let Ok(mut slot) = self.cached_state.lock() {
            *slot = Some(state.clone());
        }
        if was_running {
            self.spawn_worker(*config, state.clone())
        } else {
            Ok(())
        }
    }

    fn apply_mixer_state(&self, state: &MixerState) -> Result<()> {
        self.extras.sync_state(state)?;
        if let Ok(mut slot) = self.cached_state.lock() {
            *slot = Some(state.clone());
        }
        // Lock-free handoff: the ring is the only path into the audio thread.
        // If the ring is full the newest state is dropped there (the worker
        // drains continuously, and `cached_state` retains it for restarts).
        {
            let mut slot = self.producer.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(prod) = slot.as_mut() {
                let _ = prod.push(state.clone());
            }
        }
        Ok(())
    }

    fn meter_snapshot(&self) -> MeterSnapshot {
        self.meter_tx.borrow().clone()
    }

    fn subscribe_meters(&self) -> watch::Receiver<MeterSnapshot> {
        self.meter_tx.subscribe()
    }

    fn status(&self) -> AudioEngineStatus {
        let config = self.config.lock().map(|c| *c).unwrap_or_default();
        let output_format = self
            .telemetry
            .output_format
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();
        AudioEngineStatus {
            running: self.running.load(Ordering::SeqCst),
            backend_name: "wasapi".to_owned(),
            sample_rate: config.sample_rate,
            buffer_frames: config.buffer_frames,
            xrun_count: self.xrun_count.load(Ordering::Relaxed),
            exclusive_active: self.telemetry.exclusive_active.load(Ordering::Relaxed),
            output_format,
            virtual_mic_isolated: self.telemetry.virtual_mic_isolated.load(Ordering::Relaxed),
        }
    }

    fn start_recording(&self, source_bus: OutputBus) -> Result<RecorderStatus> {
        self.start_recording_source(source_bus.into(), WavBitDepth::Pcm16)
    }

    fn start_recording_source(
        &self,
        source: RecordingSource,
        bit_depth: WavBitDepth,
    ) -> Result<RecorderStatus> {
        let sample_rate = self
            .config
            .lock()
            .map(|c| c.sample_rate)
            .unwrap_or_default();
        self.recorder
            .start_with_options(source, bit_depth, sample_rate)
    }

    fn stop_recording(&self) -> Result<RecorderStatus> {
        self.recorder.stop()
    }

    fn recorder_status(&self) -> RecorderStatus {
        self.recorder.status()
    }

    fn trigger_sound_pad(&self, pad: &SoundPad) -> Result<()> {
        self.extras.trigger_pad(pad)
    }

    fn play_wav_file(&self, path: &Path) -> Result<()> {
        self.extras.play_wav_file(path)
    }

    fn stop_soundboard(&self) {
        self.extras.soundboard().stop_all();
    }

    fn open_plugin_editor(&self, channel_id: ChannelId, slot_id: Uuid) -> Result<()> {
        self.extras.open_plugin_editor(channel_id, slot_id)
    }

    fn isolate_app_to_virtual_endpoint(
        &self,
        pid: u32,
        app_name: &str,
        channel_kind: ChannelKind,
        used_device_ids: &[String],
    ) -> Result<Option<(String, String)>> {
        self.isolate_app_to_virtual_endpoint_with_fallback(
            pid,
            app_name,
            channel_kind,
            used_device_ids,
            &[],
        )
    }

    fn isolate_app_to_virtual_endpoint_with_fallback(
        &self,
        pid: u32,
        app_name: &str,
        channel_kind: ChannelKind,
        blocked_device_ids: &[String],
        app_used_device_ids: &[String],
    ) -> Result<Option<(String, String)>> {
        if pid == 0 {
            return Ok(None);
        }
        let devices = self.list_devices()?;
        let Some(sink) = app_routing::pick_virtual_sink_for_app_with_fallback(
            &devices,
            blocked_device_ids,
            app_used_device_ids,
            app_name,
            channel_kind,
        ) else {
            return Ok(None);
        };
        let procs = app_discovery::snapshot_processes();
        let own_pid = std::process::id();
        let tree_root = app_discovery::resolve_app_tree_pid(&procs, app_name, Some(pid), own_pid)
            .unwrap_or(pid);
        let mut tree_pids: Vec<u32> =
            app_discovery::collect_app_tree_policy_pids(&procs, tree_root, own_pid)
                .into_iter()
                .map(|(p, _)| p)
                .collect();
        if !tree_pids.contains(&pid) {
            tree_pids.push(pid);
        }
        match app_routing::set_app_tree_output_endpoint(&tree_pids, &sink.id) {
            Ok(_) => Ok(Some((sink.id, sink.name))),
            Err(err) => {
                tracing::warn!(
                    pid,
                    app_name,
                    device = %sink.name,
                    "per-app virtual isolation unavailable, falling back to PROCESS_LOOPBACK: {err}"
                );
                Ok(None)
            }
        }
    }

    fn reset_app_output_endpoint(&self, pid: u32) -> Result<()> {
        if pid == 0 {
            return Ok(());
        }
        let procs = app_discovery::snapshot_processes();
        let own_pid = std::process::id();
        let tree_root = procs
            .iter()
            .find(|p| p.pid == pid)
            .and_then(|entry| {
                app_discovery::resolve_app_tree_pid(&procs, &entry.exe_name, Some(pid), own_pid)
            })
            .unwrap_or(pid);
        let mut tree_pids: Vec<u32> =
            app_discovery::collect_app_tree_policy_pids(&procs, tree_root, own_pid)
                .into_iter()
                .map(|(p, _)| p)
                .collect();
        if !tree_pids.contains(&pid) {
            tree_pids.push(pid);
        }
        app_routing::reset_app_tree_output_endpoint(&tree_pids)
    }

    fn set_default_playback_endpoint(&self, device_id: &str) -> Result<()> {
        app_routing::set_default_playback_endpoint(device_id)
    }

    fn set_telemetry_power_mode(&self, eco_mode: bool, ui_hidden: bool) {
        self.eco_mode.store(eco_mode, Ordering::Relaxed);
        self.ui_hidden.store(ui_hidden, Ordering::Relaxed);
    }
}

#[cfg(windows)]
pub(crate) fn run_in_mta_thread<T, F>(f: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    // Isolate COM MTA initialization to a short-lived worker thread so caller
    // threads (notably the GPUI STA main thread using OleInitialize) are never
    // switched to MTA (which would cause RPC_E_CHANGED_MODE / 0x80010106).
    std::thread::Builder::new()
        .name("audiorist-wasapi-probe".to_owned())
        .spawn(move || {
            let _rt_guard = crate::system::realtime::AudioRealtimeGuard::enter();
            let _ = wasapi::initialize_mta();
            f()
        })
        .ok()?
        .join()
        .ok()
}

/// True when WASAPI enumeration can be initialized here (Windows + COM enumerator).
pub fn wasapi_available() -> bool {
    #[cfg(windows)]
    {
        run_in_mta_thread(|| wasapi::DeviceEnumerator::new().is_ok()).unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn list_devices_impl() -> Vec<AudioDeviceInfo> {
    run_in_mta_thread(list_devices_in_mta).unwrap_or_default()
}

#[cfg(windows)]
fn list_devices_in_mta() -> Vec<AudioDeviceInfo> {
    use wasapi::{DeviceEnumerator, Direction};

    let enumerator = match DeviceEnumerator::new() {
        Ok(e) => e,
        Err(_) => return Vec::new(),
    };
    let default_id = |dir: Direction| {
        enumerator
            .get_default_device(dir)
            .and_then(|d| d.get_id())
            .ok()
    };
    let default_render = default_id(Direction::Render);
    let default_capture = default_id(Direction::Capture);

    let mut out = Vec::new();
    for (direction, engine_dir) in [
        (
            crate::domain::models::AudioDirection::Output,
            Direction::Render,
        ),
        (
            crate::domain::models::AudioDirection::Input,
            Direction::Capture,
        ),
    ] {
        let collection = match enumerator.get_device_collection(engine_dir) {
            Ok(c) => c,
            Err(_) => continue,
        };
        for device in &collection {
            let device = match device {
                Ok(d) => d,
                Err(_) => continue,
            };
            let id = match device.get_id() {
                Ok(id) if !id.is_empty() => id,
                _ => continue,
            };
            let name = device
                .get_friendlyname()
                .unwrap_or_else(|_| "Unknown device".to_owned());
            let (sample_rate, channels) = device
                .get_device_format()
                .map(|fmt| (fmt.get_samplespersec(), fmt.get_nchannels()))
                .unwrap_or((48_000, 2));
            let is_default = match direction {
                crate::domain::models::AudioDirection::Output => {
                    default_render.as_deref() == Some(id.as_str())
                }
                crate::domain::models::AudioDirection::Input => {
                    default_capture.as_deref() == Some(id.as_str())
                }
            };
            out.push(AudioDeviceInfo {
                is_elgato_virtual: elgato::is_elgato_virtual(&name),
                id,
                name,
                direction,
                is_default,
                sample_rate: if sample_rate == 0 {
                    48_000
                } else {
                    sample_rate
                },
                channels: if channels == 0 { 2 } else { channels },
            });
        }
    }
    out
}

#[cfg(not(windows))]
fn list_devices_impl() -> Vec<AudioDeviceInfo> {
    Vec::new()
}

#[cfg(not(windows))]
#[allow(clippy::too_many_arguments)]
fn worker_main(
    _consumer: rtrb::Consumer<MixerState>,
    _config: AudioEngineConfig,
    _state: MixerState,
    _stop: Arc<AtomicBool>,
    _stop_notify: Arc<(Mutex<bool>, std::sync::Condvar)>,
    _running: Arc<AtomicBool>,
    _xrun: Arc<AtomicU64>,
    _reconnect_count: Arc<AtomicU64>,
    _cached_state: Arc<Mutex<Option<MixerState>>>,
    _eco_mode: Arc<AtomicBool>,
    _ui_hidden: Arc<AtomicBool>,
    _telemetry: Arc<EngineTelemetry>,
    _meter_tx: watch::Sender<MeterSnapshot>,
    init_tx: std::sync::mpsc::Sender<std::result::Result<(), String>>,
    _recorder: Arc<RecorderController>,
    _extras: Arc<BackendExtras>,
) {
    let _ = init_tx.send(Err("WASAPI is only available on Windows".to_owned()));
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn worker_main(
    mut consumer: rtrb::Consumer<MixerState>,
    config: AudioEngineConfig,
    mut state: MixerState,
    stop: Arc<AtomicBool>,
    stop_notify: Arc<(Mutex<bool>, std::sync::Condvar)>,
    running: Arc<AtomicBool>,
    xrun: Arc<AtomicU64>,
    reconnect_count: Arc<AtomicU64>,
    cached_state: Arc<Mutex<Option<MixerState>>>,
    eco_mode: Arc<AtomicBool>,
    ui_hidden: Arc<AtomicBool>,
    telemetry: Arc<EngineTelemetry>,
    meter_tx: watch::Sender<MeterSnapshot>,
    init_tx: std::sync::mpsc::Sender<std::result::Result<(), String>>,
    recorder: Arc<RecorderController>,
    extras: Arc<BackendExtras>,
) {
    let _rt_guard = crate::system::realtime::AudioRealtimeGuard::enter();
    let _ = wasapi::initialize_mta();
    // The tap is handed over once here and returned at teardown: no locks in the loop.
    let mut tap = recorder.take_tap();
    let mut init_tx = Some(init_tx);
    let mut backoff_ms = INITIAL_RECONNECT_BACKOFF_MS;
    let sync_latest_state = |consumer: &mut rtrb::Consumer<MixerState>, state: &mut MixerState| {
        while let Ok(s) = consumer.pop() {
            *state = s;
        }
        if let Ok(slot) = cached_state.lock() {
            if let Some(latest) = slot.as_ref() {
                *state = latest.clone();
            }
        }
    };
    while !stop.load(Ordering::SeqCst) {
        let started = std::time::Instant::now();
        let result = run_stream(
            &mut consumer,
            &config,
            &mut state,
            &stop,
            &xrun,
            &eco_mode,
            &ui_hidden,
            &telemetry,
            &meter_tx,
            &mut init_tx,
            &mut tap,
            &extras,
        );
        match result {
            Ok(()) => break,
            Err(err) => {
                if let Some(tx) = init_tx.take() {
                    let _ = tx.send(Err(err));
                    break;
                }
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                tracing::warn!("WASAPI audio stream interrupted ({err}); auto-recovering...");
                reconnect_count.fetch_add(1, Ordering::Relaxed);
                telemetry.set_virtual_mic_isolated(false);
                meter_tx.send_replace(inactive_snapshot());
                sync_latest_state(&mut consumer, &mut state);
                if started.elapsed() >= std::time::Duration::from_secs(5) {
                    backoff_ms = INITIAL_RECONNECT_BACKOFF_MS;
                }
                if wait_backoff_or_stop(
                    &stop,
                    &stop_notify,
                    std::time::Duration::from_millis(backoff_ms),
                ) {
                    break;
                }
                sync_latest_state(&mut consumer, &mut state);
                backoff_ms = next_reconnect_backoff_ms(backoff_ms);
            }
        }
    }
    if let Some(tap) = tap {
        recorder.restore_tap(tap);
    }
    telemetry.set_virtual_mic_isolated(false);
    running.store(false, Ordering::SeqCst);
}

/// Where a secondary render stream takes its samples from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputSource {
    Bus(BananaBus),
    Mix(MixId),
}

/// Resolved signal feed for the secondary physical output (`A2`).
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecondaryA2Source {
    /// Voicemeeter mode (`dual_output_mirror_audition == false`): independent per-channel A2 mix.
    IndependentA2,
    /// Dual physical output mirroring: plays the active auditioned mix (`My Mix`, `Stream`, or `Both`).
    Audition,
    /// Dual physical output set to `Primary` only: keeps A2 silently clocked for instant switching.
    Silent,
}

/// What audio `primary` (`A1` / `My Mix`) renders on each block.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrimaryFeed {
    /// Play the active audition mix (`engine.audition_into`).
    Audition,
    /// Play `A1` (`My Mix`) directly while physical `B1` (`Stream`) plays its own mix simultaneously.
    OwnMonitor,
    /// Silence `A1` because another physical output currently owns monitoring.
    Silent,
}

/// Resolved feed for any secondary render output slot on each render block.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecondaryFeed {
    /// Play this slot's own bus or custom mix.
    OwnSource,
    /// Mirror the active audition mix (Dual Output A2 mirroring).
    Audition,
    /// Mirror `A1` (`My Mix`) while physical `B1` plays `Stream` simultaneously.
    Monitor,
    /// Silence this physical output because another mix is currently being listened to.
    Silent,
}

/// Classifies whether a secondary output slot feeds a virtual sink (OBS/Discord/VB-Cable/Voicemeeter)
/// rather than physical speakers/headphones.
#[cfg(any(windows, test))]
pub(crate) fn is_virtual_output_source(
    source: OutputSource,
    state: &MixerState,
    device_is_virtual: bool,
) -> bool {
    match source {
        OutputSource::Bus(BananaBus::B2) => true,
        OutputSource::Bus(_) => device_is_virtual,
        OutputSource::Mix(id) => {
            device_is_virtual
                || state
                    .custom_mixes
                    .iter()
                    .any(|m| m.id == id && m.kind == MixKind::Virtual)
        }
    }
}

/// Pure routing decision for primary (`A1`, Headset/IEM) and secondary (`A2`, Speakers) outputs.
/// Returns `(primary_plays_audition, a2_source)`.
#[cfg(any(windows, test))]
pub(crate) fn resolve_dual_output_routing(
    master: &MasterBusState,
    primary_id: &str,
) -> (bool, SecondaryA2Source) {
    if !master.dual_output_mirror_audition {
        return (true, SecondaryA2Source::IndependentA2);
    }
    let has_distinct_a2 = master
        .a2
        .output_device_id
        .as_deref()
        .is_some_and(|id| !id.is_empty() && id != primary_id);
    if !has_distinct_a2 {
        return (true, SecondaryA2Source::IndependentA2);
    }
    match master.dual_output_mode {
        DualOutputMode::Primary => (true, SecondaryA2Source::Silent),
        DualOutputMode::Secondary => (false, SecondaryA2Source::Audition),
        DualOutputMode::Both => (true, SecondaryA2Source::Audition),
    }
}

/// Pure per-block listening router across `primary` (A1) and all secondary outputs.
///
/// - In Voicemeeter mode (`!dual_output_mirror_audition`): every bus/mix plays independently.
/// - In standard Audiorist mode (`dual_output_mirror_audition == true`):
///   - Virtual outputs (Stream on VB-Cable/Wave Link, B2, `MixKind::Virtual`) ALWAYS keep streaming
///     their own mix to OBS/Discord.
///   - When listening to a single mix with its own distinct physical device (e.g. physical Stream/IEM
///     on Focusrite or a physical Custom Mix), ONLY that physical device plays its mix while A1 and all
///     other physical outputs are silently clocked (instant zero-reopen switch).
///   - When listening to `Both` and `Stream`/`B1` has its own distinct physical device (e.g. `My Mix`
///     on Speakers + `IEM` on Focusrite), BOTH play simultaneously on their own assigned devices:
///     `A1` (and `A2` per Dual Output mode) plays `My Mix` while `B1` plays `Stream`/`IEM`.
///   - When listening to `My Mix`, `Both` with a virtual/unassigned/shared `B1`, or a virtual/unassigned/
///     primary-device mix, `A1` (and `A2` per Dual Output mode) plays `audition_output()` while
///     unrelated physical outputs stay silent.
#[cfg(any(windows, test))]
pub(crate) fn resolve_listening_routing_into(
    state: &MixerState,
    primary_id: &str,
    slots: &[(OutputSource, bool)],
    out_feeds: &mut [SecondaryFeed],
) -> PrimaryFeed {
    let n = slots.len().min(out_feeds.len());
    if !state.master.dual_output_mirror_audition {
        out_feeds[..n].fill(SecondaryFeed::OwnSource);
        return PrimaryFeed::OwnMonitor;
    }

    let target = state.master.effective_audition_target(&state.custom_mixes);
    let dedicated_physical_source = match target {
        AuditionTarget::Stream => {
            let src = OutputSource::Bus(BananaBus::B1);
            slots[..n]
                .iter()
                .any(|&(s, is_virt)| s == src && !is_virt)
                .then_some(src)
        }
        AuditionTarget::Custom { id } => {
            let src = OutputSource::Mix(id);
            slots[..n]
                .iter()
                .any(|&(s, is_virt)| s == src && !is_virt)
                .then_some(src)
        }
        AuditionTarget::Monitor | AuditionTarget::Both => None,
    };

    if let Some(active_src) = dedicated_physical_source {
        for (dst, &(src, is_virt)) in out_feeds[..n].iter_mut().zip(&slots[..n]) {
            *dst = if is_virt || src == active_src {
                SecondaryFeed::OwnSource
            } else {
                SecondaryFeed::Silent
            };
        }
        return PrimaryFeed::Silent;
    }

    let (primary_audible, a2_source) = resolve_dual_output_routing(&state.master, primary_id);
    let both_split_physical_b1 = target == AuditionTarget::Both
        && slots[..n]
            .iter()
            .any(|&(s, is_virt)| s == OutputSource::Bus(BananaBus::B1) && !is_virt);

    if both_split_physical_b1 {
        for (dst, &(src, is_virt)) in out_feeds[..n].iter_mut().zip(&slots[..n]) {
            *dst = if is_virt || src == OutputSource::Bus(BananaBus::B1) {
                SecondaryFeed::OwnSource
            } else if src == OutputSource::Bus(BananaBus::A2) {
                match a2_source {
                    SecondaryA2Source::IndependentA2 => SecondaryFeed::OwnSource,
                    SecondaryA2Source::Audition => SecondaryFeed::Monitor,
                    SecondaryA2Source::Silent => SecondaryFeed::Silent,
                }
            } else {
                SecondaryFeed::Silent
            };
        }
        return if primary_audible {
            PrimaryFeed::OwnMonitor
        } else {
            PrimaryFeed::Silent
        };
    }

    for (dst, &(src, is_virt)) in out_feeds[..n].iter_mut().zip(&slots[..n]) {
        *dst = if is_virt {
            SecondaryFeed::OwnSource
        } else if src == OutputSource::Bus(BananaBus::A2) {
            match a2_source {
                SecondaryA2Source::IndependentA2 => SecondaryFeed::OwnSource,
                SecondaryA2Source::Audition => SecondaryFeed::Audition,
                SecondaryA2Source::Silent => SecondaryFeed::Silent,
            }
        } else {
            SecondaryFeed::Silent
        };
    }
    if primary_audible {
        PrimaryFeed::Audition
    } else {
        PrimaryFeed::Silent
    }
}

#[cfg(test)]
pub(crate) fn resolve_listening_routing(
    state: &MixerState,
    primary_id: &str,
    slots: &[(OutputSource, bool)],
) -> (PrimaryFeed, Vec<SecondaryFeed>) {
    let mut feeds = vec![SecondaryFeed::Silent; slots.len()];
    let primary = resolve_listening_routing_into(state, primary_id, slots, &mut feeds);
    (primary, feeds)
}

/// Secondary render endpoints: A2/A3/B1/B2 and custom mixes with an assigned
/// device, skipping the primary (A1) endpoint and deduplicating by device id.
/// When a non-primary device is shared by multiple mixes, the currently listened
/// target takes priority so switching "Listening to" always follows that mix.
#[cfg_attr(not(windows), allow(dead_code))]
fn secondary_targets(state: &MixerState, primary_id: &str) -> Vec<(OutputSource, String)> {
    let mut candidates: Vec<(OutputSource, Option<&str>)> =
        Vec::with_capacity(5 + state.custom_mixes.len());
    if state.master.dual_output_mirror_audition {
        match state.master.effective_audition_target(&state.custom_mixes) {
            AuditionTarget::Custom { id } => {
                if let Some(mix) = state.custom_mixes.iter().find(|m| m.id == id) {
                    candidates.push((OutputSource::Mix(id), mix.output_device_id.as_deref()));
                }
            }
            AuditionTarget::Stream | AuditionTarget::Both => {
                candidates.push((
                    OutputSource::Bus(BananaBus::B1),
                    state.master.stream.output_device_id.as_deref(),
                ));
            }
            AuditionTarget::Monitor => {}
        }
    }
    for bus in [BananaBus::A2, BananaBus::A3, BananaBus::B1, BananaBus::B2] {
        candidates.push((
            OutputSource::Bus(bus),
            state.master.bus(bus).output_device_id.as_deref(),
        ));
    }
    for mix in &state.custom_mixes {
        candidates.push((OutputSource::Mix(mix.id), mix.output_device_id.as_deref()));
    }
    let mut out: Vec<(OutputSource, String)> = Vec::new();
    for (source, id) in candidates {
        match id {
            Some(id) if !id.is_empty() && id != primary_id && !out.iter().any(|(_, d)| d == id) => {
                out.push((source, id.to_owned()));
            }
            _ => {}
        }
    }
    out
}

/// How `AudioSource::DefaultSystemLoopback` captures "System" audio.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SystemLoopbackStrategy {
    /// Windows default render endpoint differs from Audiorist's primary output (e.g. a virtual
    /// `System` sink): endpoint loopback captures ONLY un-isolated system apps and completely
    /// excludes Discord/games routed to other endpoints (zero bleed, zero echo).
    DefaultEndpointLoopback,
    /// Windows default render endpoint IS Audiorist's primary output (or unavailable): endpoint
    /// loopback would feedback-loop, so fall back to exclude-self process loopback.
    ExcludeSelfProcessLoopback,
}

#[cfg(any(windows, test))]
pub(crate) fn collect_all_output_device_ids(
    state: &MixerState,
    primary_id: &str,
) -> std::collections::HashSet<String> {
    let mut ids = std::collections::HashSet::new();
    if !primary_id.is_empty() {
        ids.insert(primary_id.to_owned());
    }
    for bus in BananaBus::ALL {
        if let Some(id) = state
            .master
            .bus(bus)
            .output_device_id
            .as_deref()
            .filter(|s| !s.is_empty())
        {
            ids.insert(id.to_owned());
        }
    }
    for mix in &state.custom_mixes {
        if let Some(id) = mix.output_device_id.as_deref().filter(|s| !s.is_empty()) {
            ids.insert(id.to_owned());
        }
    }
    ids
}

#[cfg(any(windows, test))]
pub(crate) fn choose_system_loopback_strategy_for_outputs(
    default_render_id: Option<&str>,
    output_ids: &std::collections::HashSet<String>,
) -> SystemLoopbackStrategy {
    match default_render_id.filter(|id| !id.is_empty()) {
        Some(id) if !output_ids.contains(id) => SystemLoopbackStrategy::DefaultEndpointLoopback,
        _ => SystemLoopbackStrategy::ExcludeSelfProcessLoopback,
    }
}

#[cfg(test)]
pub(crate) fn choose_system_loopback_strategy(
    default_render_id: Option<&str>,
    primary_id: &str,
) -> SystemLoopbackStrategy {
    let mut ids = std::collections::HashSet::new();
    if !primary_id.is_empty() {
        ids.insert(primary_id.to_owned());
    }
    choose_system_loopback_strategy_for_outputs(default_render_id, &ids)
}

/// True when a bound capture must be reopened after Audiorist's rendered output set changes:
/// System loopback re-picks its strategy, and loopback of any active render endpoint
/// (A1/A2/A3/B1/B2/CustomMix) would otherwise feed Audiorist's own mix or mic straight back in.
#[cfg(any(windows, test))]
fn rebind_on_outputs_change(
    source: &crate::domain::models::AudioSource,
    output_ids: &std::collections::HashSet<String>,
) -> bool {
    use crate::domain::models::AudioSource;
    match source {
        AudioSource::DefaultSystemLoopback => true,
        AudioSource::LoopbackDevice { device_id } => output_ids.contains(device_id),
        AudioSource::Application {
            isolated_device_id: Some(id),
            ..
        } => output_ids.contains(id),
        _ => false,
    }
}

/// Convenience wrapper for tests verifying primary-only changes.
#[cfg(test)]
fn rebind_on_primary_change(source: &crate::domain::models::AudioSource, primary_id: &str) -> bool {
    let mut ids = std::collections::HashSet::new();
    if !primary_id.is_empty() {
        ids.insert(primary_id.to_owned());
    }
    rebind_on_outputs_change(source, &ids)
}

/// Control-rate capture admission result for one channel slot.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureDecision {
    /// Channel has `AudioSource::None` (or an empty device/app target).
    Inactive,
    /// Channel is allowed to open/keep its capture stream.
    Allow,
    /// Suppressed because an earlier channel already claimed this capture target.
    SuppressedDuplicate,
    /// Refused because loopback of an active Audiorist render output would cause feedback.
    RefusedOutputLoopback,
}

/// Tracks claimed capture targets across channel order so no two strips open duplicate
/// loopback or per-app streams and double-mix identical audio.
#[cfg(any(windows, test))]
#[derive(Debug, Default)]
pub(crate) struct CaptureClaimSet {
    loopback_devices: std::collections::HashSet<String>,
    system_loopback_claimed: bool,
    app_stems: std::collections::HashSet<String>,
}

#[cfg(any(windows, test))]
impl CaptureClaimSet {
    pub(crate) fn has_loopback_device(&self, device_id: &str) -> bool {
        self.loopback_devices.contains(device_id)
    }

    pub(crate) fn claim(
        &mut self,
        source: &crate::domain::models::AudioSource,
        default_render_id: Option<&str>,
        output_ids: &std::collections::HashSet<String>,
    ) -> CaptureDecision {
        use crate::domain::models::AudioSource;

        match source {
            AudioSource::None => CaptureDecision::Inactive,
            AudioSource::DefaultInput | AudioSource::InputDevice { .. } => CaptureDecision::Allow,
            AudioSource::LoopbackDevice { device_id } => {
                if device_id.is_empty() {
                    CaptureDecision::Inactive
                } else if output_ids.contains(device_id) {
                    CaptureDecision::RefusedOutputLoopback
                } else if self.loopback_devices.insert(device_id.clone()) {
                    CaptureDecision::Allow
                } else {
                    CaptureDecision::SuppressedDuplicate
                }
            }
            AudioSource::DefaultSystemLoopback => {
                if self.system_loopback_claimed {
                    return CaptureDecision::SuppressedDuplicate;
                }
                if choose_system_loopback_strategy_for_outputs(default_render_id, output_ids)
                    == SystemLoopbackStrategy::DefaultEndpointLoopback
                {
                    if let Some(def_id) = default_render_id.filter(|id| !id.is_empty()) {
                        if !self.loopback_devices.insert(def_id.to_owned()) {
                            return CaptureDecision::SuppressedDuplicate;
                        }
                    }
                }
                self.system_loopback_claimed = true;
                CaptureDecision::Allow
            }
            AudioSource::Application { process_name, .. } => {
                let stem = app_discovery::process_stem(process_name);
                if stem.is_empty() {
                    CaptureDecision::Inactive
                } else if self.app_stems.insert(stem) {
                    CaptureDecision::Allow
                } else {
                    CaptureDecision::SuppressedDuplicate
                }
            }
        }
    }
}

/// Evaluates channel sources in order, populating `out` with per-slot capture decisions
/// without heap-allocating the output buffer.
#[cfg(any(windows, test))]
pub(crate) fn resolve_capture_plan_into<'a, I>(
    sources: I,
    default_render_id: Option<&str>,
    output_ids: &std::collections::HashSet<String>,
    out: &mut [CaptureDecision],
) -> CaptureClaimSet
where
    I: IntoIterator<Item = &'a crate::domain::models::AudioSource>,
{
    let mut claims = CaptureClaimSet::default();
    for (src, dst) in sources.into_iter().zip(out.iter_mut()) {
        *dst = claims.claim(src, default_render_id, output_ids);
    }
    claims
}

#[cfg(test)]
pub(crate) fn resolve_capture_plan(
    sources: &[crate::domain::models::AudioSource],
    default_render_id: Option<&str>,
    output_ids: &std::collections::HashSet<String>,
) -> Vec<CaptureDecision> {
    let mut decisions = vec![CaptureDecision::Inactive; sources.len()];
    let _ = resolve_capture_plan_into(
        sources.iter(),
        default_render_id,
        output_ids,
        &mut decisions,
    );
    decisions
}

/// True only when a capture slot needs background retry probes (never for `None` or
/// intentionally suppressed duplicate / refused-output-loopback channels).
#[cfg(any(windows, test))]
pub(crate) fn slot_is_unresolved(
    has_stream: bool,
    source: &crate::domain::models::AudioSource,
    suppressed_duplicate: bool,
) -> bool {
    !has_stream && !suppressed_duplicate && *source != crate::domain::models::AudioSource::None
}

/// True when a channel requested the low-latency karaoke/anti-feedback capture path.
#[cfg(any(windows, test))]
pub(crate) fn is_low_latency_mic_channel(ch: &crate::domain::models::ChannelState) -> bool {
    !ch.dsp_chain.dsp_bypass
        && ch.dsp_chain.anti_feedback.enabled
        && ch.dsp_chain.anti_feedback.low_latency_mic
}

/// Computes `(prefill_target, overflow_limit)` in frames for a channel's capture `JitterQueue`.
#[cfg(any(windows, test))]
pub(crate) fn capture_jitter_limits(
    sample_rate: u32,
    frames: usize,
    low_latency: bool,
) -> (usize, usize) {
    let sr = sample_rate.max(1) as usize;
    if low_latency {
        // ~4 ms pre-fill (min 32, max 256 frames) and tight ~8–10 ms overflow trim for karaoke.
        let target = (sr / 250).max(frames / 2).clamp(32, 256);
        let limit = (target.saturating_mul(2)).max(frames.saturating_add(64));
        (target, limit)
    } else {
        let target = (sr / 50).max(frames.saturating_mul(2));
        (
            target,
            target
                .saturating_mul(3)
                .max(target.saturating_add(frames.saturating_mul(4))),
        )
    }
}

/// Tighter `(prefill_target, overflow_limit)` for OS software loopback & per-app loopback streams
/// (clocked by `audiodg.exe` in ~10 ms packets: ~15 ms cushion absorbs 10 ms bursts cleanly
/// without starving or false-tripping overflow trim).
#[cfg(any(windows, test))]
pub(crate) fn loopback_jitter_limits(sample_rate: u32, frames: usize) -> (usize, usize) {
    let sr = sample_rate.max(1) as usize;
    let target = (sr / 65).max(frames.saturating_mul(2)); // ~15.4 ms @ 48 kHz (738 frames)
    let limit = target
        .saturating_mul(3)
        .max(target.saturating_add(frames.saturating_mul(4)));
    (target, limit)
}

/// True when `source` is a software/process loopback clocked by Windows `audiodg.exe`.
#[cfg(any(windows, test))]
pub(crate) fn is_software_loopback_source(source: &crate::domain::models::AudioSource) -> bool {
    matches!(
        source,
        crate::domain::models::AudioSource::DefaultSystemLoopback
            | crate::domain::models::AudioSource::LoopbackDevice { .. }
            | crate::domain::models::AudioSource::Application { .. }
    )
}

/// Target pre-write hardware padding (in frames) for secondary `PollingShared`/`PollingExclusive`
/// render endpoints: leaves ~12–18 ms of underrun armor across 10 ms Windows shared-mode wakes
/// while keeping total latency far below 100% buffer bloat.
#[cfg(any(windows, test))]
pub(crate) fn secondary_target_padding(
    sample_rate: u32,
    frames: usize,
    buffer_size: usize,
) -> usize {
    let sr = sample_rate.max(1) as usize;
    let desired = (sr / 58).max(frames.saturating_mul(3)); // ~17.2 ms @ 48 kHz (827 frames)
    let max_safe = ((buffer_size * 2) / 5).max(frames.min(buffer_size));
    desired.min(max_safe).max(32.min(buffer_size))
}

/// Click-free continuous fractional-interpolation ASRC pacer for secondary render streams
/// driven by a different hardware crystal than the primary clocking output.
///
/// Replaces raw ±1-sample drops/repeats (audible clicks/static) with smooth variable-rate
/// linear interpolation across the entire block (±0.5% nominal, bit-exact unity inside deadband)
/// plus 32-sample crossfade recovery after any underrun or severe OS stall.
#[cfg(any(windows, test))]
#[derive(Debug, Clone)]
pub(crate) struct SecondaryPacer {
    /// Last raw input sample of the previous block (virtual coordinate `0.0`; new `l[0]` is `1.0`).
    prev_in_l: f32,
    prev_in_r: f32,
    /// Continuous fractional read cursor (`1.0` = exact `l[0]`).
    read_pos: f64,
    /// Smoothed resampling step (`1.0` = unity, `< 1.0` expands for fast DAC, `> 1.0` compresses for slow DAC).
    step: f64,
    /// Exponentially smoothed wake-boundary hardware padding.
    avg_padding: f32,
    avg_initialized: bool,
    /// Last emitted output sample (used for smooth underrun decay and fade-in recovery).
    last_out_l: f32,
    last_out_r: f32,
    /// Remaining samples in the smooth crossfade ramp after underrun/stall/feed switch.
    fade_in_rem: u16,
    fade_total: f32,
    fade_from_l: f32,
    fade_from_r: f32,
}

#[cfg(any(windows, test))]
impl SecondaryPacer {
    pub(crate) fn new() -> Self {
        Self {
            prev_in_l: 0.0,
            prev_in_r: 0.0,
            read_pos: 1.0,
            step: 1.0,
            avg_padding: 0.0,
            avg_initialized: false,
            last_out_l: 0.0,
            last_out_r: 0.0,
            fade_in_rem: 0,
            fade_total: 32.0,
            fade_from_l: 0.0,
            fade_from_r: 0.0,
        }
    }

    /// Triggers a click-free crossfade from the last emitted sample over `frames` samples.
    pub(crate) fn trigger_crossfade(&mut self, frames: u16) {
        self.fade_from_l = self.last_out_l;
        self.fade_from_r = self.last_out_r;
        self.fade_in_rem = frames;
        self.fade_total = f32::from(frames.max(1));
    }

    /// Resamples/paces one stereo block into `out_l`/`out_r` without heap allocation (once primed).
    /// Pass `update_clock = true` on the first sub-block of each primary WASAPI wake so splitting a
    /// 10 ms wake into sub-blocks (`256 + 224`) does not introduce artificial padding sawtooth.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pace_block(
        &mut self,
        l: &[f32],
        r: &[f32],
        padding: usize,
        buffer_size: usize,
        target_pad: usize,
        update_clock: bool,
        out_l: &mut Vec<f32>,
        out_r: &mut Vec<f32>,
    ) {
        out_l.clear();
        out_r.clear();
        if !self.read_pos.is_finite() || !self.step.is_finite() {
            self.read_pos = 1.0;
            self.step = 1.0;
        }
        let block_len = l.len().min(r.len());
        let available = buffer_size.saturating_sub(padding);
        if block_len == 0 {
            return;
        }
        if available == 0 {
            self.prev_in_l = l[block_len - 1];
            self.prev_in_r = r[block_len - 1];
            self.read_pos = 1.0;
            self.trigger_crossfade(32);
            return;
        }

        let target = target_pad.clamp(32.min(buffer_size), (buffer_size / 2).max(1));

        // 1. Hardware underrun (`padding == 0`): prepend smooth decay cushion and fade audio back in.
        if padding == 0 {
            let want_prepend = target.saturating_sub(block_len);
            let prepend_decay = want_prepend.min(available.saturating_sub(block_len));
            for _ in 0..prepend_decay {
                self.last_out_l *= 0.92;
                self.last_out_r *= 0.92;
                if self.last_out_l.abs() < 1e-6 {
                    self.last_out_l = 0.0;
                }
                if self.last_out_r.abs() < 1e-6 {
                    self.last_out_r = 0.0;
                }
                out_l.push(self.last_out_l);
                out_r.push(self.last_out_r);
            }
            self.read_pos = 1.0;
            self.step = 1.0;
            self.avg_padding = target as f32;
            self.avg_initialized = true;
            self.trigger_crossfade(32);
        } else if update_clock {
            if !self.avg_initialized {
                self.avg_padding = padding as f32;
                self.avg_initialized = true;
            } else {
                self.avg_padding = self.avg_padding * 0.88 + (padding as f32) * 0.12;
            }
            let deadband = (target / 3).max(128) as f32;
            let err = self.avg_padding - target as f32;
            let urgent_low = target / 3;
            let urgent_high = (buffer_size.saturating_mul(3)) / 4;
            let target_step: f64 = if padding < urgent_low {
                // Fast secondary DAC approaching underrun: gently expand output smoothly.
                0.992
            } else if padding > urgent_high {
                // Severe latency buildup (OS stall / slow DAC): smoothly compress without hard drops.
                1.015
            } else if err > deadband {
                (1.0 + f64::from(err - deadband) * 0.000_012).clamp(1.000_05, 1.005)
            } else if err < -deadband {
                (1.0 - f64::from(-deadband - err) * 0.000_012).clamp(0.995, 0.999_95)
            } else {
                1.0
            };
            self.step = self.step * 0.75 + target_step * 0.25;
            if target_step == 1.0 && (self.step - 1.0).abs() < 5e-5 {
                self.step = 1.0;
                if (self.read_pos - 1.0).abs() < 1e-4 {
                    self.read_pos = 1.0;
                }
            }
        }

        let remaining_avail = available.saturating_sub(out_l.len());
        // Fast bit-exact unity path when clocks are locked within deadband.
        if (self.step - 1.0).abs() < 1e-9
            && (self.read_pos - 1.0).abs() < 1e-9
            && self.fade_in_rem == 0
            && remaining_avail >= block_len
        {
            out_l.extend_from_slice(&l[..block_len]);
            out_r.extend_from_slice(&r[..block_len]);
            self.prev_in_l = l[block_len - 1];
            self.prev_in_r = r[block_len - 1];
            self.last_out_l = self.prev_in_l;
            self.last_out_r = self.prev_in_r;
            return;
        }

        // Continuous fractional linear interpolation across `[prev_in, l[0..block_len]]`.
        let end_pos = block_len as f64;
        while self.read_pos <= end_pos && out_l.len() < available {
            let p = self.read_pos;
            let (mut ol, mut or) = if p <= 0.0 {
                (self.prev_in_l, self.prev_in_r)
            } else if p >= end_pos {
                (l[block_len - 1], r[block_len - 1])
            } else {
                let i0 = p.floor() as usize;
                let frac = (p - i0 as f64) as f32;
                let (s0l, s0r) = if i0 == 0 {
                    (self.prev_in_l, self.prev_in_r)
                } else {
                    (l[i0 - 1], r[i0 - 1])
                };
                let (s1l, s1r) = (l[i0], r[i0]);
                (s0l + (s1l - s0l) * frac, s0r + (s1r - s0r) * frac)
            };
            if self.fade_in_rem > 0 {
                let total = self.fade_total.max(1.0);
                let done = total - f32::from(self.fade_in_rem);
                let t = (done / total).clamp(0.0, 1.0);
                ol = self.fade_from_l * (1.0 - t) + ol * t;
                or = self.fade_from_r * (1.0 - t) + or * t;
                self.fade_in_rem -= 1;
            }
            out_l.push(ol);
            out_r.push(or);
            self.last_out_l = ol;
            self.last_out_r = or;
            self.read_pos += self.step;
        }

        if self.read_pos <= end_pos {
            // Ran out of WASAPI free space mid-block (severe stall): resync cleanly with fade-in.
            self.read_pos = 1.0;
            self.trigger_crossfade(32);
        } else {
            self.read_pos = (self.read_pos - end_pos).clamp(0.0, 2.0);
        }
        self.prev_in_l = l[block_len - 1];
        self.prev_in_r = r[block_len - 1];
    }
}

/// Zero-allocation crossfader for `primary` (`A1`) output transitions across `PrimaryFeed` and
/// `AuditionTarget` changes so listening switches never pop or click.
#[cfg(any(windows, test))]
#[derive(Debug, Clone)]
pub(crate) struct PrimaryCrossfader {
    prev_feed: PrimaryFeed,
    prev_target: AuditionTarget,
    rem: u16,
    total: f32,
    from_l: f32,
    from_r: f32,
    last_l: f32,
    last_r: f32,
}

#[cfg(any(windows, test))]
impl PrimaryCrossfader {
    pub(crate) fn new() -> Self {
        Self {
            prev_feed: PrimaryFeed::Silent,
            prev_target: AuditionTarget::Monitor,
            rem: 0,
            total: 64.0,
            from_l: 0.0,
            from_r: 0.0,
            last_l: 0.0,
            last_r: 0.0,
        }
    }

    pub(crate) fn apply_in_place(
        &mut self,
        feed: PrimaryFeed,
        target: AuditionTarget,
        l: &mut [f32],
        r: &mut [f32],
    ) {
        let n = l.len().min(r.len());
        if n == 0 {
            return;
        }
        if self.prev_feed != feed || self.prev_target != target {
            self.from_l = self.last_l;
            self.from_r = self.last_r;
            self.rem = 64;
            self.total = 64.0;
            self.prev_feed = feed;
            self.prev_target = target;
        }
        if self.rem > 0 {
            let total = self.total.max(1.0);
            for (sl, sr) in l[..n].iter_mut().zip(&mut r[..n]) {
                if self.rem == 0 {
                    break;
                }
                let done = total - f32::from(self.rem);
                let t = (done / total).clamp(0.0, 1.0);
                let nl = if sl.is_finite() { *sl } else { 0.0 };
                let nr = if sr.is_finite() { *sr } else { 0.0 };
                *sl = self.from_l * (1.0 - t) + nl * t;
                *sr = self.from_r * (1.0 - t) + nr * t;
                self.rem -= 1;
            }
        }
        let tail_l = l[n - 1];
        let tail_r = r[n - 1];
        self.last_l = if tail_l.is_finite() { tail_l } else { 0.0 };
        self.last_r = if tail_r.is_finite() { tail_r } else { 0.0 };
    }
}
/// How often unresolved sources/outputs are retried and app PIDs re-checked.
#[cfg(windows)]
const REBIND_TICK: std::time::Duration = std::time::Duration::from_secs(2);

/// Negotiated wire sample encoding for stereo WASAPI render streams.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenderWireFormat {
    F32,
    I32,
    I24In32,
    I24Packed,
    I16,
}

#[cfg(any(windows, test))]
impl RenderWireFormat {
    pub(crate) const fn frame_bytes(self) -> usize {
        match self {
            Self::F32 | Self::I32 | Self::I24In32 => 8,
            Self::I24Packed => 6,
            Self::I16 => 4,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::F32 => "32-bit Float",
            Self::I32 => "32-bit PCM",
            Self::I24In32 => "24-bit PCM",
            Self::I24Packed => "24-bit Packed",
            Self::I16 => "16-bit PCM",
        }
    }
}

#[cfg(any(windows, test))]
#[inline]
fn clean_unit_sample(s: f32) -> f32 {
    if s.is_finite() {
        s.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Appends interleaved stereo samples encoded as `fmt` into `buf` without allocating if pre-sized.
#[cfg(any(windows, test))]
pub(crate) fn interleave_format_append(
    buf: &mut Vec<u8>,
    l: &[f32],
    r: &[f32],
    fmt: RenderWireFormat,
) {
    match fmt {
        RenderWireFormat::F32 => {
            for (&a, &b) in l.iter().zip(r) {
                let a = if a.is_finite() { a } else { 0.0 };
                let b = if b.is_finite() { b } else { 0.0 };
                buf.extend_from_slice(&a.to_le_bytes());
                buf.extend_from_slice(&b.to_le_bytes());
            }
        }
        RenderWireFormat::I32 => {
            for (&a, &b) in l.iter().zip(r) {
                let ia = (f64::from(clean_unit_sample(a)) * 2_147_483_647.0).round() as i32;
                let ib = (f64::from(clean_unit_sample(b)) * 2_147_483_647.0).round() as i32;
                buf.extend_from_slice(&ia.to_le_bytes());
                buf.extend_from_slice(&ib.to_le_bytes());
            }
        }
        RenderWireFormat::I24In32 => {
            for (&a, &b) in l.iter().zip(r) {
                let ia = ((f64::from(clean_unit_sample(a)) * 8_388_607.0).round() as i32) << 8;
                let ib = ((f64::from(clean_unit_sample(b)) * 8_388_607.0).round() as i32) << 8;
                buf.extend_from_slice(&ia.to_le_bytes());
                buf.extend_from_slice(&ib.to_le_bytes());
            }
        }
        RenderWireFormat::I24Packed => {
            for (&a, &b) in l.iter().zip(r) {
                let ia =
                    ((f64::from(clean_unit_sample(a)) * 8_388_607.0).round() as i32).to_le_bytes();
                let ib =
                    ((f64::from(clean_unit_sample(b)) * 8_388_607.0).round() as i32).to_le_bytes();
                buf.extend_from_slice(&ia[..3]);
                buf.extend_from_slice(&ib[..3]);
            }
        }
        RenderWireFormat::I16 => {
            for (&a, &b) in l.iter().zip(r) {
                let ia = (clean_unit_sample(a) * 32_767.0).round() as i16;
                let ib = (clean_unit_sample(b) * 32_767.0).round() as i16;
                buf.extend_from_slice(&ia.to_le_bytes());
                buf.extend_from_slice(&ib.to_le_bytes());
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn interleave_format(buf: &mut Vec<u8>, l: &[f32], r: &[f32], fmt: RenderWireFormat) {
    buf.clear();
    interleave_format_append(buf, l, r, fmt);
}

#[cfg(windows)]
struct RenderStream {
    device_id: String,
    client: wasapi::AudioClient,
    render: wasapi::AudioRenderClient,
    wire_format: RenderWireFormat,
    exclusive: bool,
    buffer_size_frames: usize,
    target_padding_frames: usize,
    pacer: SecondaryPacer,
}

#[cfg(windows)]
impl RenderStream {
    /// Initializes float-stereo shared render on `device`; the caller attaches an event
    /// handle (event modes) and then calls `start` or `start_with_prefill`.
    fn open_shared(
        device: &wasapi::Device,
        format: &wasapi::WaveFormat,
        mode: wasapi::StreamMode,
    ) -> std::result::Result<Self, wasapi::WasapiError> {
        let mut client = device.get_iaudioclient()?;
        client.initialize_client(format, wasapi::Direction::Render, mode, None)?;
        let render = client.get_audiorenderclient()?;
        let buffer_size_frames = client.get_buffer_size()? as usize;
        Ok(Self {
            device_id: device.get_id()?,
            client,
            render,
            wire_format: RenderWireFormat::F32,
            exclusive: false,
            buffer_size_frames,
            target_padding_frames: buffer_size_frames / 2,
            pacer: SecondaryPacer::new(),
        })
    }

    /// Negotiates a hardware-supported Exclusive stereo format (`F32 -> I32 -> I24In32 -> I24Packed -> I16`)
    /// with `WAVEFORMATEX`/`WAVEFORMATEXTENSIBLE` quirks and aligned device periods so USB DACs,
    /// speakers, and VB-Audio cables never fail with `AUDCLNT_E_UNSUPPORTED_FORMAT` (`0x88890008`).
    fn open_exclusive(
        device: &wasapi::Device,
        sample_rate: u32,
        desired_hns: i64,
        event_driven: bool,
    ) -> std::result::Result<Self, String> {
        use wasapi::{Direction, SampleType, StreamMode, WaveFormat};

        const CANDIDATES: &[(usize, usize, SampleType, RenderWireFormat)] = &[
            (32, 32, SampleType::Float, RenderWireFormat::F32),
            (32, 32, SampleType::Int, RenderWireFormat::I32),
            (32, 24, SampleType::Int, RenderWireFormat::I24In32),
            (24, 24, SampleType::Int, RenderWireFormat::I24Packed),
            (16, 16, SampleType::Int, RenderWireFormat::I16),
        ];

        let dev_name = device
            .get_friendlyname()
            .unwrap_or_else(|_| "output device".to_owned());
        let mut last_err = String::new();
        for &(store_bits, valid_bits, stype, wire_fmt) in CANDIDATES {
            let probe = match device.get_iaudioclient() {
                Ok(c) => c,
                Err(e) => {
                    last_err = e.to_string();
                    continue;
                }
            };
            let wanted =
                WaveFormat::new(store_bits, valid_bits, stype, sample_rate as usize, 2, None);
            let Ok(negotiated) = probe.is_supported_exclusive_with_quirks(&wanted) else {
                continue;
            };
            let (def_period, min_period) = probe
                .get_device_period()
                .unwrap_or((desired_hns.max(10_000), desired_hns.max(10_000)));
            let aligned = probe
                .calculate_aligned_period_near(desired_hns.max(min_period), Some(128), &negotiated)
                .unwrap_or(def_period);

            let try_periods = if aligned == def_period {
                vec![aligned]
            } else {
                vec![aligned, def_period]
            };
            for period_hns in try_periods {
                let mut client = match device.get_iaudioclient() {
                    Ok(c) => c,
                    Err(e) => {
                        last_err = e.to_string();
                        continue;
                    }
                };
                let mode = if event_driven {
                    StreamMode::EventsExclusive { period_hns }
                } else {
                    let buf_hns = client
                        .calculate_aligned_period_near(
                            (desired_hns * 8).max(400_000).max(period_hns * 4),
                            Some(128),
                            &negotiated,
                        )
                        .unwrap_or(period_hns.max(400_000));
                    StreamMode::PollingExclusive {
                        buffer_duration_hns: buf_hns,
                        period_hns,
                    }
                };
                match client.initialize_client(&negotiated, Direction::Render, mode, None) {
                    Ok(()) => {
                        let render = client.get_audiorenderclient().map_err(|e| e.to_string())?;
                        let device_id = device.get_id().map_err(|e| e.to_string())?;
                        let buffer_size_frames =
                            client.get_buffer_size().map_err(|e| e.to_string())? as usize;
                        return Ok(Self {
                            device_id,
                            client,
                            render,
                            wire_format: wire_fmt,
                            exclusive: true,
                            buffer_size_frames,
                            target_padding_frames: buffer_size_frames / 2,
                            pacer: SecondaryPacer::new(),
                        });
                    }
                    Err(e) => {
                        last_err = e.to_string();
                    }
                }
            }
        }
        Err(format!(
            "Exclusive Mode unsupported at {sample_rate} Hz on `{dev_name}` ({}). Check Windows Sound -> Advanced -> 'Allow applications to take exclusive control' or switch to 48 kHz.",
            if last_err.is_empty() {
                "no compatible PCM/float exclusive format".to_owned()
            } else {
                last_err
            }
        ))
    }

    /// Primes the entire endpoint buffer with silence, then starts playback (event-driven primary).
    fn start(&self) -> std::result::Result<(), wasapi::WasapiError> {
        self.start_with_prefill(None)
    }

    /// Primes either `prefill_frames` (for low-latency secondary outputs) or the full available
    /// buffer (`None`, for event-driven primary) with silence, then starts playback.
    fn start_with_prefill(
        &self,
        prefill_frames: Option<usize>,
    ) -> std::result::Result<(), wasapi::WasapiError> {
        let available = self.client.get_available_space_in_frames()? as usize;
        let frames = match prefill_frames {
            Some(target) => target.min(available),
            None => available,
        };
        if frames > 0 {
            let bytes = frames * self.wire_format.frame_bytes();
            self.render.write_to_device(&vec![0u8; bytes], None)?;
        }
        self.client.start_stream()
    }

    /// Click-free fractional-ASRC write for secondary render streams: absorbs crystal drift
    /// across mismatched DACs with continuous linear interpolation (zero raw sample drops/repeats).
    fn write_paced(
        &mut self,
        l: &[f32],
        r: &[f32],
        update_clock: bool,
        scratch_l: &mut Vec<f32>,
        scratch_r: &mut Vec<f32>,
        buf: &mut Vec<u8>,
    ) -> std::result::Result<(), wasapi::WasapiError> {
        let padding = self.client.get_current_padding()? as usize;
        self.pacer.pace_block(
            l,
            r,
            padding,
            self.buffer_size_frames,
            self.target_padding_frames,
            update_clock,
            scratch_l,
            scratch_r,
        );
        if scratch_l.is_empty() {
            return Ok(());
        }
        buf.clear();
        interleave_format_append(buf, scratch_l, scratch_r, self.wire_format);
        self.render.write_to_device(buf, None)
    }
}

#[cfg(windows)]
impl Drop for RenderStream {
    fn drop(&mut self) {
        let _ = self.client.stop_stream();
    }
}

/// Per-channel capture binding. `stream: None` with a non-`None` source means
/// unresolved (device missing, app not running) and is retried when signaled by `BackgroundMonitor`,
/// unless `suppressed_duplicate` marks it intentionally silenced.
#[cfg(windows)]
struct CaptureSlot {
    source: crate::domain::models::AudioSource,
    stream: Option<super::process_loopback::CaptureStream>,
    /// PID a process-loopback stream is bound to, for exit detection.
    pid: Option<u32>,
    /// Windows default render endpoint a `DefaultSystemLoopback` stream was opened against;
    /// a change reopens it so the loopback strategy follows the OS default.
    bound_default_render_id: Option<String>,
    /// Intentionally suppressed duplicate or refused output loopback so `BackgroundMonitor`
    /// never spins 2s retry probes.
    suppressed_duplicate: bool,
    queue: JitterQueue,
}

#[cfg(windows)]
struct WatchSlotSummary {
    source: crate::domain::models::AudioSource,
    bound_pid: Option<u32>,
    bound_default_render_id: Option<String>,
    is_bound: bool,
    suppressed_duplicate: bool,
    unresolved: bool,
}

#[cfg(windows)]
struct WatchSpec {
    slots: Vec<WatchSlotSummary>,
    output_ids: std::collections::HashSet<String>,
    has_unresolved_outputs: bool,
    preferred_primary_id: Option<String>,
    active_primary_id: String,
}

#[cfg(windows)]
struct MonitorProbeResult {
    procs: Vec<super::app_discovery::ProcessEntry>,
    default_render_id: Option<String>,
    rebind_captures: bool,
    rebind_outputs: bool,
    rebind_primary: bool,
}

/// Low-priority background watcher that owns ALL periodic OS probing (`CreateToolhelp32Snapshot`,
/// Windows default playback endpoint COM queries, and `AudioPolicyConfig` process-tree pinning)
/// completely off the real-time WASAPI render thread.
///
/// Sleeps on `recv_timeout(REBIND_TICK)` when idle and only pushes to the lock-free `rtrb` ring
/// when a capture or output stream actually needs to open/reopen — so steady-state gameplay does
/// zero process snapshots, zero COM RPCs, and zero allocations on the audio thread.
#[cfg(windows)]
struct BackgroundMonitor {
    spec_tx: std::sync::mpsc::SyncSender<WatchSpec>,
    result_rx: rtrb::Consumer<MonitorProbeResult>,
}

#[cfg(windows)]
impl BackgroundMonitor {
    fn spawn() -> Option<Self> {
        use super::app_discovery::{
            collect_app_tree_policy_pids, is_running, resolve_app_tree_pid, snapshot_processes,
        };
        use crate::domain::models::AudioSource;

        let (spec_tx, spec_rx) = std::sync::mpsc::sync_channel::<WatchSpec>(4);
        let (mut result_tx, result_rx) = rtrb::RingBuffer::new(4);
        std::thread::Builder::new()
            .name("audiorist-rebind-watch".to_owned())
            .spawn(move || {
                crate::system::realtime::demote_background_thread();
                let _ = wasapi::initialize_mta();
                let mut enumerator = wasapi::DeviceEnumerator::new().ok();
                let own_pid = std::process::id();
                let mut current: Option<WatchSpec> = None;
                let mut enforced: Vec<(usize, String, String)> = Vec::new();
                let mut prev_sources: Vec<AudioSource> = Vec::new();

                let query_default_render =
                    |enumerator: &mut Option<wasapi::DeviceEnumerator>| -> Option<String> {
                        if let Some(id) = enumerator.as_ref().and_then(|e| {
                            e.get_default_device(wasapi::Direction::Render)
                                .and_then(|d| d.get_id())
                                .ok()
                        }) {
                            return Some(id);
                        }
                        *enumerator = wasapi::DeviceEnumerator::new().ok();
                        enumerator.as_ref().and_then(|e| {
                            e.get_default_device(wasapi::Direction::Render)
                                .and_then(|d| d.get_id())
                                .ok()
                        })
                    };
                let has_active_render_device =
                    |enumerator: &mut Option<wasapi::DeviceEnumerator>, target_id: &str| -> bool {
                        let check = |e: &wasapi::DeviceEnumerator| -> Option<bool> {
                            let col = e.get_device_collection(wasapi::Direction::Render).ok()?;
                            for dev in (&col).into_iter().flatten() {
                                if dev.get_id().ok().as_deref() == Some(target_id) {
                                    return Some(true);
                                }
                            }
                            Some(false)
                        };
                        if let Some(found) = enumerator.as_ref().and_then(check) {
                            return found;
                        }
                        *enumerator = wasapi::DeviceEnumerator::new().ok();
                        enumerator.as_ref().and_then(check).unwrap_or(false)
                    };

                let enforce_policies =
                    |spec: &WatchSpec,
                     procs: &[super::app_discovery::ProcessEntry],
                     default_now: Option<&str>,
                     enforced: &mut Vec<(usize, String, String)>| {
                        for (i, slot) in spec.slots.iter().enumerate() {
                            if slot.suppressed_duplicate {
                                continue;
                            }
                            let AudioSource::Application {
                                process_name,
                                pid,
                                isolated_device_id: Some(dev_id),
                                ..
                            } = &slot.source
                            else {
                                continue;
                            };
                            if dev_id.is_empty()
                                || spec.output_ids.contains(dev_id)
                                || default_now == Some(dev_id.as_str())
                            {
                                continue;
                            }
                            let Some(root_pid) = slot.bound_pid.or_else(|| {
                                resolve_app_tree_pid(procs, process_name, *pid, own_pid)
                            }) else {
                                continue;
                            };
                            let tree = collect_app_tree_policy_pids(procs, root_pid, own_pid);
                            let mut missing_pids = Vec::new();
                            let mut missing_entries = Vec::new();
                            for (p, stem) in tree {
                                if !enforced
                                    .iter()
                                    .any(|(idx, s, d)| *idx == i && s == &stem && d == dev_id)
                                {
                                    missing_pids.push(p);
                                    missing_entries.push((i, stem, dev_id.clone()));
                                }
                            }
                            if !missing_pids.is_empty()
                                && app_routing::set_app_tree_output_endpoint(&missing_pids, dev_id)
                                    .is_ok()
                            {
                                enforced.extend(missing_entries);
                            }
                        }
                    };

                loop {
                    let wake_from_spec = match spec_rx.recv_timeout(REBIND_TICK) {
                        Ok(mut spec) => {
                            while let Ok(newer) = spec_rx.try_recv() {
                                spec = newer;
                            }
                            // Clear cached policy stems for slots whose source changed or unbound.
                            for (i, slot) in spec.slots.iter().enumerate() {
                                if prev_sources.get(i) != Some(&slot.source)
                                    || slot.bound_pid.is_none()
                                {
                                    enforced.retain(|(idx, _, _)| *idx != i);
                                }
                            }
                            enforced.retain(|(idx, _, _)| *idx < spec.slots.len());
                            prev_sources = spec.slots.iter().map(|s| s.source.clone()).collect();
                            current = Some(spec);
                            true
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => false,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    };

                    let Some(spec) = current.as_ref() else {
                        continue;
                    };

                    let has_bound_system = spec
                        .slots
                        .iter()
                        .any(|s| s.is_bound && s.source == AudioSource::DefaultSystemLoopback);
                    let has_isolated_app = spec.slots.iter().any(|s| {
                        !s.suppressed_duplicate
                            && matches!(
                                s.source,
                                AudioSource::Application {
                                    isolated_device_id: Some(ref d),
                                    ..
                                } if !d.is_empty()
                            )
                    });
                    let has_bound_app = spec.slots.iter().any(|s| s.bound_pid.is_some());
                    let has_unresolved_app = spec.slots.iter().any(|s| {
                        s.unresolved && matches!(s.source, AudioSource::Application { .. })
                    });
                    let has_unresolved_non_app = spec.slots.iter().any(|s| {
                        s.unresolved
                            && !matches!(
                                s.source,
                                AudioSource::None | AudioSource::Application { .. }
                            )
                    });
                    let check_primary = spec
                        .preferred_primary_id
                        .as_deref()
                        .is_some_and(|pref| pref != spec.active_primary_id)
                        || spec.preferred_primary_id.is_none();

                    // On immediate spec updates (e.g. channel added/re-isolated), only enforce
                    // process-tree policy pinning off-thread without triggering a redundant rebind.
                    if wake_from_spec {
                        if has_isolated_app {
                            let default_now = query_default_render(&mut enumerator);
                            let procs = snapshot_processes();
                            enforce_policies(spec, &procs, default_now.as_deref(), &mut enforced);
                        }
                        continue;
                    }

                    if !(has_bound_system
                        || has_isolated_app
                        || has_bound_app
                        || has_unresolved_app
                        || has_unresolved_non_app
                        || spec.has_unresolved_outputs
                        || check_primary)
                    {
                        continue;
                    }

                    let default_now = if has_bound_system
                        || has_isolated_app
                        || spec.preferred_primary_id.is_none()
                    {
                        query_default_render(&mut enumerator)
                    } else {
                        None
                    };

                    let procs = if has_bound_app || has_unresolved_app || has_isolated_app {
                        snapshot_processes()
                    } else {
                        Vec::new()
                    };

                    if has_isolated_app {
                        enforce_policies(spec, &procs, default_now.as_deref(), &mut enforced);
                    }

                    let system_moved = has_bound_system
                        && spec.slots.iter().any(|s| {
                            s.is_bound
                                && s.source == AudioSource::DefaultSystemLoopback
                                && s.bound_default_render_id != default_now
                        });
                    let app_exited = spec.slots.iter().any(|s| {
                        matches!(
                            (s.bound_pid, &s.source),
                            (Some(pid), AudioSource::Application { process_name, .. })
                                if !is_running(&procs, pid, process_name)
                        )
                    });
                    let unresolved_app_ready = spec.slots.iter().any(|s| {
                        s.unresolved
                            && matches!(
                                &s.source,
                                AudioSource::Application { process_name, pid, .. }
                                    if resolve_app_tree_pid(&procs, process_name, *pid, own_pid)
                                        .is_some()
                            )
                    });
                    let rebind_captures = system_moved
                        || app_exited
                        || unresolved_app_ready
                        || has_unresolved_non_app;
                    let rebind_outputs = spec.has_unresolved_outputs;
                    let rebind_primary = match spec.preferred_primary_id.as_deref() {
                        Some(pref) => {
                            pref != spec.active_primary_id
                                && has_active_render_device(&mut enumerator, pref)
                        }
                        None => default_now
                            .as_deref()
                            .is_some_and(|id| !id.is_empty() && id != spec.active_primary_id),
                    };

                    if rebind_captures || rebind_outputs || rebind_primary {
                        let _ = result_tx.push(MonitorProbeResult {
                            procs,
                            default_render_id: default_now,
                            rebind_captures,
                            rebind_outputs,
                            rebind_primary,
                        });
                    }
                }
            })
            .ok()?;
        Some(Self { spec_tx, result_rx })
    }

    fn update_spec(
        &self,
        slots: &[CaptureSlot],
        output_ids: &std::collections::HashSet<String>,
        outputs: &[OutputSlot],
        preferred_primary_id: Option<&str>,
        active_primary_id: &str,
    ) {
        let spec = WatchSpec {
            slots: slots
                .iter()
                .map(|s| WatchSlotSummary {
                    source: s.source.clone(),
                    bound_pid: s.pid,
                    bound_default_render_id: s.bound_default_render_id.clone(),
                    is_bound: s.stream.is_some(),
                    suppressed_duplicate: s.suppressed_duplicate,
                    unresolved: s.unresolved(),
                })
                .collect(),
            output_ids: output_ids.clone(),
            has_unresolved_outputs: outputs.iter().any(|o| o.stream.is_none()),
            preferred_primary_id: preferred_primary_id
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
            active_primary_id: active_primary_id.to_owned(),
        };
        let _ = self.spec_tx.try_send(spec);
    }

    fn pop_latest(&mut self) -> Option<MonitorProbeResult> {
        let mut latest = None;
        while let Ok(res) = self.result_rx.pop() {
            latest = Some(res);
        }
        latest
    }
}

#[cfg(windows)]
impl CaptureSlot {
    fn unresolved(&self) -> bool {
        slot_is_unresolved(
            self.stream.is_some(),
            &self.source,
            self.suppressed_duplicate,
        )
    }
}

#[cfg(windows)]
struct OutputSlot {
    source: OutputSource,
    last_feed: SecondaryFeed,
    last_source: OutputSource,
    device_id: String,
    device_is_virtual: bool,
    is_virtual: bool,
    stream: Option<RenderStream>,
}

#[cfg(windows)]
struct RenderCtx {
    enumerator: wasapi::DeviceEnumerator,
    sample_rate: u32,
    frames: usize,
    buffer_hns: i64,
    format: wasapi::WaveFormat,
    /// Endpoint id the primary (A1) stream plays on.
    primary_id: String,
    /// All render endpoint ids Audiorist currently outputs to (A1–B2 + custom mixes).
    /// Loopback of any of these is refused so Audiorist never captures its own mic or mix.
    output_ids: std::collections::HashSet<String>,
}

#[cfg(windows)]
fn open_primary(
    enumerator: &wasapi::DeviceEnumerator,
    requested: Option<&str>,
    config: &AudioEngineConfig,
    format: &wasapi::WaveFormat,
    buffer_hns: i64,
) -> std::result::Result<(RenderStream, wasapi::Handle), String> {
    use wasapi::{Direction, StreamMode};

    let device = match requested.filter(|id| !id.is_empty()) {
        Some(id) => enumerator
            .get_device(id)
            .or_else(|_| enumerator.get_default_device(Direction::Render)),
        None => enumerator.get_default_device(Direction::Render),
    }
    .map_err(|e| e.to_string())?;
    let stream = if config.exclusive_mode {
        RenderStream::open_exclusive(&device, config.sample_rate, buffer_hns, true)?
    } else {
        let mode = StreamMode::EventsShared {
            autoconvert: true, // sets AUTOCONVERTPCM | SRC_DEFAULT_QUALITY
            buffer_duration_hns: buffer_hns,
        };
        RenderStream::open_shared(&device, format, mode).map_err(|e| e.to_string())?
    };
    let event = stream
        .client
        .set_get_eventhandle()
        .map_err(|e| e.to_string())?;
    stream.start().map_err(|e| e.to_string())?;
    Ok((stream, event))
}

#[cfg(windows)]
fn open_output(
    ctx: &RenderCtx,
    device_id: &str,
    isolate_exclusive: bool,
) -> (Option<RenderStream>, bool) {
    let Ok(device) = ctx.enumerator.get_device(device_id) else {
        return (None, false);
    };
    let device_is_virtual = device
        .get_friendlyname()
        .ok()
        .is_some_and(|name| app_routing::classify_virtual_sink_name(&name).is_some());
    // For virtual mic/mix sinks (e.g. `MicFX` on `CABLE In 16ch`), try PollingExclusive FIRST:
    // Exclusive mode bypasses Windows `audiodg.exe` shared software mixing so Discord Entire-Screen
    // Share (`VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK`) cannot capture the user's mic, while the
    // virtual cable's Capture side (`CABLE Output`) still feeds Discord Voice Input cleanly!
    if isolate_exclusive && device_is_virtual {
        if let Ok(mut stream) =
            RenderStream::open_exclusive(&device, ctx.sample_rate, ctx.buffer_hns, false)
        {
            let target_pad =
                secondary_target_padding(ctx.sample_rate, ctx.frames, stream.buffer_size_frames);
            stream.target_padding_frames = target_pad;
            let prefill = (target_pad + ctx.frames).min((stream.buffer_size_frames * 3) / 4);
            if stream.start_with_prefill(Some(prefill)).is_ok() {
                return (Some(stream), true);
            }
        }
    }
    let mode = wasapi::StreamMode::PollingShared {
        autoconvert: true,
        buffer_duration_hns: (ctx.buffer_hns * 8).max(400_000),
    };
    let stream = RenderStream::open_shared(&device, &ctx.format, mode)
        .ok()
        .and_then(|mut s| {
            let target_pad =
                secondary_target_padding(ctx.sample_rate, ctx.frames, s.buffer_size_frames);
            s.target_padding_frames = target_pad;
            let prefill = (target_pad + ctx.frames).min((s.buffer_size_frames * 3) / 4);
            s.start_with_prefill(Some(prefill)).ok().map(|()| s)
        });
    (stream, device_is_virtual)
}

/// Opens one channel source; `None` = silent or unresolved right now.
///
/// - Loopback of ANY endpoint Audiorist renders to (`ctx.output_ids`) is strictly refused
///   so Audiorist never captures its own mix or MicFX bus back into an input channel.
/// - `AudioSource::Application` ALWAYS prefers per-process loopback (`open_include_process`)
///   scoped strictly to that app's process tree (refusing `own_pid` and any ancestor),
///   even when `isolated_device_id` is set via `AudioPolicyConfig`: that way the app stays
///   isolated off speakers/System AND can never capture mic/other-app bleed from a shared
///   virtual cable like `CABLE Input`. Endpoint loopback is only used as a fallback when
///   the app IS running, `open_include_process` fails, and the sink is not an Audiorist output.
///
/// Returns `(stream, bound pid, default render id System loopback was opened against)`.
#[cfg(windows)]
fn open_source(
    ctx: &RenderCtx,
    source: &crate::domain::models::AudioSource,
    procs: &[super::app_discovery::ProcessEntry],
    shared_isolated_sink: bool,
) -> Option<(
    super::process_loopback::CaptureStream,
    Option<u32>,
    Option<String>,
)> {
    use super::process_loopback::CaptureStream;
    use crate::domain::models::AudioSource;
    use wasapi::Direction;

    let open_loopback_safe = |device: wasapi::Device| {
        if device
            .get_id()
            .ok()
            .is_some_and(|id| ctx.output_ids.contains(&id))
        {
            return None;
        }
        CaptureStream::open_device(&device, ctx.sample_rate, ctx.buffer_hns).ok()
    };
    let stream = match source {
        AudioSource::None => None,
        AudioSource::DefaultInput => CaptureStream::open_device(
            &ctx.enumerator.get_default_device(Direction::Capture).ok()?,
            ctx.sample_rate,
            ctx.buffer_hns,
        )
        .ok(),
        AudioSource::InputDevice { device_id } => CaptureStream::open_device(
            &ctx.enumerator.get_device(device_id).ok()?,
            ctx.sample_rate,
            ctx.buffer_hns,
        )
        .ok(),
        AudioSource::LoopbackDevice { device_id } => {
            open_loopback_safe(ctx.enumerator.get_device(device_id).ok()?)
        }
        AudioSource::DefaultSystemLoopback => {
            // Process loopback (exclude-self) hears EVERY render endpoint, including per-app
            // virtual sinks (Discord, games): prefer endpoint loopback of the OS default when
            // it is separated from ALL Audiorist outputs so neither Audiorist nor isolated apps bleed.
            let default_dev = ctx.enumerator.get_default_device(Direction::Render).ok();
            let default_id = default_dev.as_ref().and_then(|d| d.get_id().ok());
            let exclude_self = || CaptureStream::open_exclude_self(ctx.sample_rate).ok();
            let stream = match choose_system_loopback_strategy_for_outputs(
                default_id.as_deref(),
                &ctx.output_ids,
            ) {
                SystemLoopbackStrategy::DefaultEndpointLoopback => default_dev
                    .and_then(open_loopback_safe)
                    .or_else(exclude_self),
                SystemLoopbackStrategy::ExcludeSelfProcessLoopback => exclude_self(),
            };
            return stream.map(|s| (s, None, default_id));
        }
        AudioSource::Application {
            process_name,
            pid,
            isolated_device_id,
            ..
        } => {
            let own_pid = std::process::id();
            let app_pid =
                super::app_discovery::resolve_app_tree_pid(procs, process_name, *pid, own_pid)?;
            if let Ok(stream) = CaptureStream::open_include_process(app_pid, ctx.sample_rate) {
                return Some((stream, Some(app_pid), None));
            }
            // Fallback for older Windows or protected processes where process loopback fails:
            // only capture the isolated virtual sink if the app is running, the sink is dedicated
            // to this single channel (not shared quarantine), and it is not an Audiorist output.
            if !shared_isolated_sink {
                if let Some(dev_id) = isolated_device_id.as_deref().filter(|s| !s.is_empty()) {
                    if let Some(stream) = ctx
                        .enumerator
                        .get_device(dev_id)
                        .ok()
                        .and_then(open_loopback_safe)
                    {
                        return Some((stream, Some(app_pid), None));
                    }
                }
            }
            return None;
        }
    };
    stream.map(|s| (s, None, None))
}

/// Hot-rebinds capture slots to `state`: changed sources reopen immediately; when
/// `prefetched` is supplied by `BackgroundMonitor`, uses those off-thread process &
/// default-device snapshots with zero blocking `CreateToolhelp32Snapshot` calls on the audio thread.
#[cfg(windows)]
fn rebind_captures(
    slots: &mut [CaptureSlot],
    state: &MixerState,
    ctx: &RenderCtx,
    tick: bool,
    prefetched: Option<(&[super::app_discovery::ProcessEntry], Option<&str>)>,
    queue_cap: usize,
) -> bool {
    use super::app_discovery::{is_running, snapshot_processes};
    use crate::domain::models::{AudioSource, MAX_CHANNELS};

    let mut open_now = [false; MAX_CHANNELS];
    let mut changed = false;
    let slot_count = slots.len().min(MAX_CHANNELS);
    for (i, slot) in slots.iter_mut().take(slot_count).enumerate() {
        let want = state
            .channels
            .get(i)
            .map_or(&AudioSource::None, |c| &c.source);
        if slot.source != *want {
            slot.source = want.clone();
            slot.stream = None;
            slot.pid = None;
            slot.bound_default_render_id = None;
            slot.suppressed_duplicate = false;
            slot.queue.clear();
            open_now[i] = true;
            changed = true;
        } else {
            open_now[i] = tick && slot.unresolved();
        }
    }
    let has_system_loopback = slots
        .iter()
        .take(slot_count)
        .any(|s| s.source == AudioSource::DefaultSystemLoopback);
    let default_now = if has_system_loopback {
        match prefetched {
            Some((_, Some(def))) => Some(def.to_owned()),
            _ => ctx
                .enumerator
                .get_default_device(wasapi::Direction::Render)
                .and_then(|d| d.get_id())
                .ok(),
        }
    } else {
        None
    };
    let mut decisions = [CaptureDecision::Inactive; MAX_CHANNELS];
    let claims = resolve_capture_plan_into(
        slots.iter().take(slot_count).map(|s| &s.source),
        default_now.as_deref(),
        &ctx.output_ids,
        &mut decisions[..slot_count],
    );
    for (i, slot) in slots.iter_mut().take(slot_count).enumerate() {
        match decisions[i] {
            CaptureDecision::Inactive => {
                if slot.suppressed_duplicate {
                    slot.suppressed_duplicate = false;
                    changed = true;
                }
                slot.queue.release();
                open_now[i] = false;
            }
            CaptureDecision::SuppressedDuplicate | CaptureDecision::RefusedOutputLoopback => {
                if slot.stream.is_some()
                    || slot.pid.is_some()
                    || slot.bound_default_render_id.is_some()
                    || !slot.suppressed_duplicate
                {
                    slot.stream = None;
                    slot.pid = None;
                    slot.bound_default_render_id = None;
                    slot.suppressed_duplicate = true;
                    changed = true;
                }
                slot.queue.release();
                open_now[i] = false;
            }
            CaptureDecision::Allow => {
                if slot.suppressed_duplicate {
                    slot.suppressed_duplicate = false;
                    open_now[i] = true;
                    changed = true;
                }
            }
        }
    }
    let bound_system =
        |s: &CaptureSlot| s.stream.is_some() && s.source == AudioSource::DefaultSystemLoopback;
    if tick && slots.iter().take(slot_count).any(bound_system) {
        for (i, slot) in slots.iter_mut().take(slot_count).enumerate() {
            if bound_system(slot) && slot.bound_default_render_id != default_now {
                slot.stream = None;
                slot.bound_default_render_id = None;
                slot.queue.clear();
                open_now[i] = true;
                changed = true;
            }
        }
    }
    let check_bound = tick && slots.iter().take(slot_count).any(|s| s.pid.is_some());
    let want_app = slots
        .iter()
        .take(slot_count)
        .zip(open_now)
        .any(|(s, o)| o && matches!(s.source, AudioSource::Application { .. }));
    if !check_bound && !open_now.iter().any(|&o| o) {
        return changed;
    }
    let owned_procs;
    let procs: &[super::app_discovery::ProcessEntry] = if let Some((p, _)) = prefetched {
        p
    } else if check_bound || want_app {
        owned_procs = snapshot_processes();
        &owned_procs
    } else {
        &[]
    };
    for (i, slot) in slots.iter_mut().take(slot_count).enumerate() {
        if let (true, Some(pid), AudioSource::Application { process_name, .. }) =
            (check_bound, slot.pid, &slot.source)
        {
            if !is_running(procs, pid, process_name) {
                slot.stream = None;
                slot.pid = None;
                open_now[i] = decisions[i] == CaptureDecision::Allow;
                changed = true;
            }
        }
        if open_now[i] {
            let shared_sink = match &slot.source {
                AudioSource::Application {
                    isolated_device_id: Some(dev_id),
                    ..
                } if !dev_id.is_empty() => {
                    claims.has_loopback_device(dev_id)
                        || state
                            .channels
                            .iter()
                            .enumerate()
                            .take(slot_count)
                            .filter(|&(j, c)| {
                                decisions[j] == CaptureDecision::Allow
                                    && matches!(
                                        &c.source,
                                        AudioSource::Application {
                                            isolated_device_id: Some(other),
                                            ..
                                        } if other == dev_id
                                    )
                            })
                            .count()
                            > 1
                }
                _ => false,
            };
            slot.queue.ensure_capacity(queue_cap);
            if let Some((stream, pid, bound)) = open_source(ctx, &slot.source, procs, shared_sink) {
                slot.stream = Some(stream);
                slot.pid = pid;
                slot.bound_default_render_id = bound;
                slot.suppressed_duplicate = false;
                changed = true;
            }
        }
    }
    changed
}

#[cfg(windows)]
fn prefers_exclusive_isolation(source: OutputSource, state: &MixerState) -> bool {
    match source {
        OutputSource::Mix(id) => state
            .custom_mixes
            .iter()
            .any(|m| m.id == id && m.kind == MixKind::Virtual),
        OutputSource::Bus(BananaBus::B2) => true,
        OutputSource::Bus(_) => false,
    }
}

/// Reconciles secondary outputs with `state`; preserves open WASAPI streams when
/// a device merely switches source (zero-glitch listening switches), opens new
/// targets immediately, and retries failed ones on `tick`.
#[cfg(windows)]
fn rebind_outputs(
    outputs: &mut Vec<OutputSlot>,
    state: &MixerState,
    ctx: &RenderCtx,
    telemetry: &EngineTelemetry,
    tick: bool,
) {
    let targets = secondary_targets(state, &ctx.primary_id);
    outputs.retain(|o| targets.iter().any(|(_, d)| *d == o.device_id));
    for o in outputs.iter_mut() {
        if let Some((source, _)) = targets.iter().find(|(_, d)| *d == o.device_id) {
            o.source = *source;
        }
        let want_excl = prefers_exclusive_isolation(o.source, state);
        if tick && o.stream.is_none() {
            let (stream, dev_virt) = open_output(ctx, &o.device_id, want_excl);
            o.stream = stream;
            o.device_is_virtual = dev_virt;
            o.last_feed = SecondaryFeed::Silent;
        }
        o.is_virtual = is_virtual_output_source(o.source, state, o.device_is_virtual);
    }
    for (source, device_id) in targets {
        if !outputs.iter().any(|o| o.device_id == device_id) {
            let want_excl = prefers_exclusive_isolation(source, state);
            let (stream, device_is_virtual) = open_output(ctx, &device_id, want_excl);
            let is_virtual = is_virtual_output_source(source, state, device_is_virtual);
            outputs.push(OutputSlot {
                source,
                last_feed: SecondaryFeed::Silent,
                last_source: source,
                device_id,
                device_is_virtual,
                is_virtual,
                stream,
            });
        }
    }
    let any_virt_excl = outputs
        .iter()
        .any(|o| o.is_virtual && o.stream.as_ref().is_some_and(|s| s.exclusive));
    telemetry.set_virtual_mic_isolated(any_virt_excl);
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn run_stream(
    consumer: &mut rtrb::Consumer<MixerState>,
    config: &AudioEngineConfig,
    state: &mut MixerState,
    stop: &AtomicBool,
    xrun: &AtomicU64,
    eco_mode: &AtomicBool,
    ui_hidden: &AtomicBool,
    telemetry: &EngineTelemetry,
    meter_tx: &watch::Sender<MeterSnapshot>,
    init_tx: &mut Option<std::sync::mpsc::Sender<std::result::Result<(), String>>>,
    tap: &mut Option<super::recorder::RecorderTap>,
    extras: &BackendExtras,
) -> std::result::Result<(), String> {
    use crate::domain::models::{AudioSource, MAX_CHANNELS, MAX_CUSTOM_MIXES};
    use wasapi::{DeviceEnumerator, SampleType, WaveFormat};

    let sr = config.sample_rate.max(1);
    let frames = (config.buffer_frames.max(32)) as usize;
    let buffer_hns = (frames as i64 * 10_000_000) / i64::from(sr);
    let format = WaveFormat::new(32, 32, SampleType::Float, sr as usize, 2, None);

    let enumerator = DeviceEnumerator::new().map_err(|e| e.to_string())?;
    let mut primary_req = state.master.monitor.output_device_id.clone();
    let (mut primary, mut event) = open_primary(
        &enumerator,
        primary_req.as_deref(),
        config,
        &format,
        buffer_hns,
    )?;
    telemetry.set_primary(primary.wire_format.label(), primary.exclusive);
    let primary_id = primary.device_id.clone();
    let output_ids = collect_all_output_device_ids(state, &primary_id);
    let mut ctx = RenderCtx {
        enumerator,
        sample_rate: sr,
        frames,
        buffer_hns,
        format,
        primary_id,
        output_ids,
    };
    let queue_cap = sr as usize / 5;
    let (jitter_target, jitter_limit) = capture_jitter_limits(sr, frames, false);
    let (loopback_target, loopback_limit) = loopback_jitter_limits(sr, frames);
    let (low_lat_target, low_lat_limit) = capture_jitter_limits(sr, frames, true);
    let mut slots: Vec<CaptureSlot> = (0..MAX_CHANNELS)
        .map(|_| CaptureSlot {
            source: AudioSource::None,
            stream: None,
            pid: None,
            bound_default_render_id: None,
            suppressed_duplicate: false,
            queue: JitterQueue::empty(),
        })
        .collect();
    let mut bg_monitor = BackgroundMonitor::spawn();
    let mut outputs: Vec<OutputSlot> = Vec::with_capacity(4 + MAX_CUSTOM_MIXES);
    let _ = rebind_captures(&mut slots, state, &ctx, false, None, queue_cap);
    rebind_outputs(&mut outputs, state, &ctx, telemetry, false);
    if let Some(mon) = bg_monitor.as_ref() {
        mon.update_spec(
            &slots,
            &ctx.output_ids,
            &outputs,
            primary_req.as_deref(),
            &ctx.primary_id,
        );
    }
    if let Some(tx) = init_tx.take() {
        let _ = tx.send(Ok(()));
    }

    let mut engine = AudioMixerEngine::with_config(config);
    extras.attach(&mut engine);
    engine.set_state(state);
    let mut input_l: Vec<Vec<f32>> = vec![vec![0.0; frames]; MAX_CHANNELS];
    let mut input_r: Vec<Vec<f32>> = vec![vec![0.0; frames]; MAX_CHANNELS];
    let mut out_l = vec![0.0f32; frames];
    let mut out_r = vec![0.0f32; frames];
    let mut stream_l = vec![0.0f32; frames];
    let mut stream_r = vec![0.0f32; frames];
    let silent_buf = vec![0.0f32; frames];
    // Pre-sized for worst-case underrun cushion + full stereo block: zero RT reallocations.
    let sec_cap = (frames * 4).max(2_048);
    let mut sec_out_l: Vec<f32> = Vec::with_capacity(sec_cap);
    let mut sec_out_r: Vec<f32> = Vec::with_capacity(sec_cap);
    let mut byte_buf: Vec<u8> = Vec::with_capacity(sec_cap * 8);
    let init_primary_frames = primary.buffer_size_frames.max(frames);
    let mut primary_byte_buf: Vec<u8> = Vec::with_capacity(init_primary_frames * 8);
    // Pre-allocated meter snapshot scratch reused across ~65 Hz / ~15 Hz publishes (zero per-block allocs).
    let mut meter_scratch = MeterSnapshot {
        timestamp_ms: 0,
        active: true,
        channels: Vec::with_capacity(MAX_CHANNELS),
        monitor_master: Default::default(),
        stream_master: Default::default(),
        custom_mix_meters: Vec::with_capacity(MAX_CUSTOM_MIXES),
        master_spectrum: SpectrumData::default(),
        selected_spectrum: SpectrumData::default(),
    };
    // Publish at ~65 Hz normally or ~15 Hz in Eco Mode while audio is moving,
    // staying strictly zero-wakeup when silent via `send_if_modified`.
    let publish_interval_samples = (sr as usize / 65).max(frames);
    let eco_publish_interval = (sr as usize / 15).max(frames);
    let mut publish_samples = 0usize;
    let mut consecutive_timeouts: u32 = 0;
    let mut primary_crossfader = PrimaryCrossfader::new();

    let install_primary = |p: RenderStream,
                           e: wasapi::Handle,
                           primary: &mut RenderStream,
                           event: &mut wasapi::Handle,
                           ctx: &mut RenderCtx,
                           primary_byte_buf: &mut Vec<u8>,
                           consecutive_timeouts: &mut u32,
                           primary_crossfader: &mut PrimaryCrossfader| {
        ctx.primary_id = p.device_id.clone();
        telemetry.set_primary(p.wire_format.label(), p.exclusive);
        let want_cap = p.buffer_size_frames.max(frames) * 8;
        if primary_byte_buf.capacity() < want_cap {
            primary_byte_buf.reserve(want_cap - primary_byte_buf.capacity());
        }
        *primary = p;
        *event = e;
        *consecutive_timeouts = 0;
        *primary_crossfader = PrimaryCrossfader::new();
    };

    let release_affected_captures =
        |slots: &mut [CaptureSlot], output_ids: &std::collections::HashSet<String>| {
            for slot in slots
                .iter_mut()
                .filter(|s| rebind_on_outputs_change(&s.source, output_ids))
            {
                slot.stream = None;
                slot.pid = None;
                slot.bound_default_render_id = None;
                slot.suppressed_duplicate = false;
                slot.queue.release();
            }
        };

    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let mut monitor_spec_dirty = false;
        // Drain latest mixer state without ever blocking, then hot-rebind only what changed.
        let mut latest: Option<MixerState> = None;
        while let Ok(s) = consumer.pop() {
            latest = Some(s);
        }
        if let Some(s) = latest {
            *state = s;
            engine.set_state(state);
            let mut outputs_changed = false;
            if state.master.monitor.output_device_id != primary_req {
                primary_req = state.master.monitor.output_device_id.clone();
                monitor_spec_dirty = true;
                // On failure keep playing on the current endpoint; BackgroundMonitor reattaches when ready.
                if let Ok((p, e)) = open_primary(
                    &ctx.enumerator,
                    primary_req.as_deref(),
                    config,
                    &ctx.format,
                    buffer_hns,
                ) {
                    if p.device_id != ctx.primary_id {
                        outputs_changed = true;
                        install_primary(
                            p,
                            e,
                            &mut primary,
                            &mut event,
                            &mut ctx,
                            &mut primary_byte_buf,
                            &mut consecutive_timeouts,
                            &mut primary_crossfader,
                        );
                    }
                }
            }
            let next_output_ids = collect_all_output_device_ids(state, &ctx.primary_id);
            if next_output_ids != ctx.output_ids {
                ctx.output_ids = next_output_ids;
                outputs_changed = true;
            }
            if outputs_changed {
                // Never keep a stale System strategy or a loopback of any active Audiorist output.
                release_affected_captures(&mut slots, &ctx.output_ids);
            }
            let any_source_changed = slots.iter().enumerate().any(|(i, slot)| {
                let want = state
                    .channels
                    .get(i)
                    .map_or(&AudioSource::None, |c| &c.source);
                slot.source != *want
            });
            if (any_source_changed || outputs_changed)
                && rebind_captures(&mut slots, state, &ctx, outputs_changed, None, queue_cap)
            {
                monitor_spec_dirty = true;
            }
            let prev_out_len = outputs.len();
            let prev_unresolved = outputs.iter().filter(|o| o.stream.is_none()).count();
            rebind_outputs(&mut outputs, state, &ctx, telemetry, false);
            if outputs_changed
                || outputs.len() != prev_out_len
                || outputs.iter().filter(|o| o.stream.is_none()).count() != prev_unresolved
            {
                monitor_spec_dirty = true;
            }
        }
        // Lock-free poll for off-thread probe alerts (only arrives when something actually changed).
        if let Some(probe) = bg_monitor.as_mut().and_then(BackgroundMonitor::pop_latest) {
            let mut force_rebind_captures = probe.rebind_captures;
            let mut force_rebind_outputs = probe.rebind_outputs;
            if probe.rebind_primary {
                if let Ok((p, e)) = open_primary(
                    &ctx.enumerator,
                    primary_req.as_deref(),
                    config,
                    &ctx.format,
                    buffer_hns,
                ) {
                    if p.device_id != ctx.primary_id {
                        install_primary(
                            p,
                            e,
                            &mut primary,
                            &mut event,
                            &mut ctx,
                            &mut primary_byte_buf,
                            &mut consecutive_timeouts,
                            &mut primary_crossfader,
                        );
                        ctx.output_ids = collect_all_output_device_ids(state, &ctx.primary_id);
                        release_affected_captures(&mut slots, &ctx.output_ids);
                        force_rebind_captures = true;
                        force_rebind_outputs = true;
                        monitor_spec_dirty = true;
                    }
                }
            }
            let prefetched =
                if probe.rebind_captures && (!probe.rebind_primary || !probe.procs.is_empty()) {
                    Some((probe.procs.as_slice(), probe.default_render_id.as_deref()))
                } else {
                    None
                };
            if force_rebind_captures
                && rebind_captures(&mut slots, state, &ctx, true, prefetched, queue_cap)
            {
                monitor_spec_dirty = true;
            }
            if force_rebind_outputs {
                let prev_len = outputs.len();
                let before = outputs.iter().filter(|o| o.stream.is_none()).count();
                rebind_outputs(&mut outputs, state, &ctx, telemetry, true);
                if outputs.len() != prev_len
                    || outputs.iter().filter(|o| o.stream.is_none()).count() != before
                {
                    monitor_spec_dirty = true;
                }
            }
        }

        // Non-blocking capture drain; a dead stream becomes unresolved (notifies background monitor).
        let drain_captures = |slots: &mut [CaptureSlot], dirty: &mut bool| {
            for slot in slots.iter_mut() {
                if let Some(stream) = slot.stream.as_mut() {
                    if stream
                        .read_stereo_into(&mut slot.queue.l, &mut slot.queue.r)
                        .is_err()
                    {
                        slot.stream = None;
                        slot.pid = None;
                        slot.bound_default_render_id = None;
                        *dirty = true;
                    }
                }
            }
        };
        drain_captures(&mut slots, &mut monitor_spec_dirty);
        if monitor_spec_dirty {
            if let Some(mon) = bg_monitor.as_ref() {
                mon.update_spec(
                    &slots,
                    &ctx.output_ids,
                    &outputs,
                    primary_req.as_deref(),
                    &ctx.primary_id,
                );
            }
            monitor_spec_dirty = false;
        }

        match event.wait_for_event(200) {
            Ok(()) => {
                consecutive_timeouts = 0;
            }
            Err(wasapi::WasapiError::EventTimeout) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                xrun.fetch_add(1, Ordering::Relaxed);
                consecutive_timeouts = consecutive_timeouts.saturating_add(1);
                if consecutive_timeouts >= HUNG_CLOCK_TIMEOUT_LIMIT {
                    return Err("WASAPI render clock stalled".to_owned());
                }
                continue;
            }
            Err(e) => return Err(e.to_string()),
        }
        // Pull packets that arrived while waiting on the render event so jitter stays minimal.
        drain_captures(&mut slots, &mut monitor_spec_dirty);

        let available = primary
            .client
            .get_available_space_in_frames()
            .map_err(|e| e.to_string())? as usize;
        primary_byte_buf.clear();
        let mut written = 0usize;
        let receiver_count = meter_tx.receiver_count();
        let has_meter_subs =
            receiver_count > 0 && !(ui_hidden.load(Ordering::Relaxed) && receiver_count <= 1);
        let is_eco = eco_mode.load(Ordering::Relaxed);
        let active_publish_interval = if is_eco {
            eco_publish_interval
        } else {
            publish_interval_samples
        };
        // 75% overlapping Hann FFT (512-sample hop on 2048-pt FFT = 10.7 ms @ 48 kHz) eliminates
        // window-edge amplitude modulation flicker; Eco Mode drops to 2048-pt only for selected channel.
        let spectrum_hop = if !has_meter_subs {
            None
        } else if is_eco {
            state.selected_spectrum_channel.map(|_| 2048)
        } else {
            Some(512)
        };
        while written < available {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let n = (available - written).min(frames);
            let channel_count = state.channels.len().min(MAX_CHANNELS);
            for (i, slot) in slots.iter_mut().enumerate().take(channel_count) {
                if slot.stream.is_none() && slot.queue.is_settled_silent() {
                    input_l[i][..n].fill(0.0);
                    input_r[i][..n].fill(0.0);
                    continue;
                }
                let low_lat = state
                    .channels
                    .get(i)
                    .is_some_and(is_low_latency_mic_channel);
                let (target, limit) = if low_lat {
                    (low_lat_target, low_lat_limit)
                } else if is_software_loopback_source(&slot.source) {
                    (loopback_target, loopback_limit)
                } else {
                    (jitter_target, jitter_limit)
                };
                slot.queue.pop_into_with_limit(
                    &mut input_l[i][..n],
                    &mut input_r[i][..n],
                    target,
                    limit,
                );
            }
            let inputs: [(&[f32], &[f32]); MAX_CHANNELS] =
                std::array::from_fn(|i| (&input_l[i][..n], &input_r[i][..n]));
            publish_samples += n;
            let publish_now = has_meter_subs && publish_samples >= active_publish_interval;
            if publish_now {
                publish_samples = 0;
            }
            engine.process_block_into(
                &inputs[..channel_count],
                &mut out_l[..n],
                &mut out_r[..n],
                &mut stream_l[..n],
                &mut stream_r[..n],
                spectrum_hop,
                publish_now.then_some(&mut meter_scratch),
            );
            if let Some(tap) = tap.as_mut() {
                let both = engine.both_output();
                tap.push_mix_block(
                    (&out_l[..n], &out_r[..n]),
                    (&stream_l[..n], &stream_r[..n]),
                    both,
                    |id| engine.custom_mix_output(id),
                );
            }
            let mut slot_meta = [(OutputSource::Bus(BananaBus::A2), false); 4 + MAX_CUSTOM_MIXES];
            let mut secondary_feeds = [SecondaryFeed::Silent; 4 + MAX_CUSTOM_MIXES];
            let slot_count = outputs.len().min(slot_meta.len());
            for (k, o) in outputs.iter().take(slot_count).enumerate() {
                slot_meta[k] = (o.source, o.is_virtual);
            }
            let primary_feed = resolve_listening_routing_into(
                state,
                &ctx.primary_id,
                &slot_meta[..slot_count],
                &mut secondary_feeds[..slot_count],
            );
            let audition_target = state.master.effective_audition_target(&state.custom_mixes);
            let audition_target_switched = audition_target != primary_crossfader.prev_target;
            for (idx, o) in outputs.iter_mut().enumerate() {
                let Some(stream) = o.stream.as_mut() else {
                    continue;
                };
                let feed = secondary_feeds
                    .get(idx)
                    .copied()
                    .unwrap_or(SecondaryFeed::Silent);
                if o.last_feed != feed
                    || (feed == SecondaryFeed::OwnSource && o.last_source != o.source)
                    || (feed == SecondaryFeed::Audition && audition_target_switched)
                {
                    stream.pacer.trigger_crossfade(64);
                    o.last_feed = feed;
                    o.last_source = o.source;
                }
                let (l, r) = match feed {
                    SecondaryFeed::Silent => (&silent_buf[..n], &silent_buf[..n]),
                    SecondaryFeed::Audition => engine.audition_output(),
                    SecondaryFeed::Monitor => engine.bus_output(BananaBus::A1),
                    SecondaryFeed::OwnSource => match o.source {
                        OutputSource::Bus(bus) => engine.bus_output(bus),
                        OutputSource::Mix(id) => match engine.custom_mix_output(id) {
                            Some(block) => block,
                            None => (&silent_buf[..n], &silent_buf[..n]),
                        },
                    },
                };
                if stream
                    .write_paced(
                        l,
                        r,
                        written == 0,
                        &mut sec_out_l,
                        &mut sec_out_r,
                        &mut byte_buf,
                    )
                    .is_err()
                {
                    o.stream = None;
                    o.last_feed = SecondaryFeed::Silent;
                    monitor_spec_dirty = true;
                }
            }
            match primary_feed {
                PrimaryFeed::Audition => {
                    engine.audition_into(&mut out_l[..n], &mut out_r[..n]);
                }
                PrimaryFeed::OwnMonitor => {
                    // `out_l`/`out_r` already carries A1 (`My Mix`) from `engine.process_block_into`.
                }
                PrimaryFeed::Silent => {
                    out_l[..n].fill(0.0);
                    out_r[..n].fill(0.0);
                }
            }
            primary_crossfader.apply_in_place(
                primary_feed,
                audition_target,
                &mut out_l[..n],
                &mut out_r[..n],
            );
            interleave_format_append(
                &mut primary_byte_buf,
                &out_l[..n],
                &out_r[..n],
                primary.wire_format,
            );
            written += n;

            if publish_now {
                meter_tx.send_if_modified(|current| {
                    if meters_changed(current, &meter_scratch) {
                        current.clone_from(&meter_scratch);
                        true
                    } else {
                        false
                    }
                });
            }
        }
        if !primary_byte_buf.is_empty() {
            primary
                .render
                .write_to_device(&primary_byte_buf, None)
                .map_err(|e| e.to_string())?;
        }
        if monitor_spec_dirty {
            if let Some(mon) = bg_monitor.as_ref() {
                mon.update_spec(
                    &slots,
                    &ctx.output_ids,
                    &outputs,
                    primary_req.as_deref(),
                    &ctx.primary_id,
                );
            }
        }
    }
    Ok(())
}

/// Backend factory: `"mock"`, `"wasapi"`, or `"auto"` (WASAPI when enumeration
/// works, otherwise the deterministic mock — e.g. headless CI). Unknown modes
/// fall back to the mock so startup never hard-fails on configuration typos.
pub fn create_audio_backend(mode: &str) -> Arc<dyn AudioBackend> {
    match mode.to_ascii_lowercase().as_str() {
        "wasapi" => Arc::new(WasapiAudioBackend::new()),
        "auto" => {
            if wasapi_available() {
                Arc::new(WasapiAudioBackend::new())
            } else {
                Arc::new(MockAudioBackend::new_paced())
            }
        }
        _ => Arc::new(MockAudioBackend::new_paced()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_devices_is_graceful() {
        let backend = WasapiAudioBackend::new();
        assert_eq!(backend.backend_name(), "wasapi");
        // Headless/no-device systems: enumeration must not panic; empty is fine.
        let devices = backend.list_devices().unwrap_or_default();
        for d in &devices {
            assert!(!d.id.is_empty());
            if d.is_elgato_virtual {
                assert!(
                    d.name.to_ascii_lowercase().contains("elgato")
                        || d.name.to_ascii_lowercase().contains("wave")
                );
            }
        }
        let _ = backend.stop();
        assert!(!backend.status().running);
        assert_eq!(backend.status().backend_name, "wasapi");
    }

    #[test]
    fn secondary_targets_skip_primary_unassigned_and_duplicates() {
        use crate::domain::models::{CustomMixState, MixKind};
        let mut state = MixerState::default_studio();
        state.master.a2.output_device_id = Some("phones".into());
        state.master.a3.output_device_id = Some("primary".into());
        state.master.b2.output_device_id = Some(String::new());
        let mix = |device: &str| CustomMixState {
            id: uuid::Uuid::new_v4(),
            name: "Mix".into(),
            kind: MixKind::Hardware,
            output_device_id: Some(device.into()),
            gain_db: 0.0,
            muted: false,
            color_accent: "#64748B".into(),
        };
        state.custom_mixes = vec![mix("phones"), mix("speakers")];
        let speakers = state.custom_mixes[1].id;
        assert_eq!(
            secondary_targets(&state, "primary"),
            [
                (OutputSource::Bus(BananaBus::A2), "phones".to_owned()),
                (OutputSource::Mix(speakers), "speakers".to_owned()),
            ]
        );
    }

    #[test]
    fn system_loopback_uses_endpoint_only_when_default_is_separated_from_primary() {
        use SystemLoopbackStrategy::*;
        assert_eq!(
            choose_system_loopback_strategy(Some("system-sink"), "headphones"),
            DefaultEndpointLoopback
        );
        assert_eq!(
            choose_system_loopback_strategy(Some("headphones"), "headphones"),
            ExcludeSelfProcessLoopback
        );
        assert_eq!(
            choose_system_loopback_strategy(None, "headphones"),
            ExcludeSelfProcessLoopback
        );
        assert_eq!(
            choose_system_loopback_strategy(Some(""), "headphones"),
            ExcludeSelfProcessLoopback
        );
    }

    #[test]
    fn primary_change_rebinds_system_and_loopbacks_of_new_primary_only() {
        use crate::domain::models::AudioSource;
        let app = |isolated: Option<&str>| AudioSource::Application {
            process_name: "Discord.exe".into(),
            pid: None,
            isolated_device_id: isolated.map(str::to_owned),
            isolated_device_name: None,
        };
        let loopback = |id: &str| AudioSource::LoopbackDevice {
            device_id: id.into(),
        };
        assert!(rebind_on_primary_change(
            &AudioSource::DefaultSystemLoopback,
            "hp"
        ));
        assert!(rebind_on_primary_change(&loopback("hp"), "hp"));
        assert!(!rebind_on_primary_change(&loopback("speakers"), "hp"));
        assert!(rebind_on_primary_change(&app(Some("hp")), "hp"));
        assert!(!rebind_on_primary_change(&app(Some("discord-sink")), "hp"));
        assert!(!rebind_on_primary_change(&app(None), "hp"));
        assert!(!rebind_on_primary_change(&AudioSource::DefaultInput, "hp"));
        assert!(!rebind_on_primary_change(
            &AudioSource::InputDevice {
                device_id: "hp".into()
            },
            "hp"
        ));
    }

    #[test]
    fn dual_output_routing_switches_primary_secondary_both_and_voicemeeter() {
        let mut master = MasterBusState::default();
        master.a2.output_device_id = Some("speakers".into());
        master.dual_output_mirror_audition = true;

        // Primary (IEM/Headset): A1 audible, A2 silent.
        master.dual_output_mode = DualOutputMode::Primary;
        assert_eq!(
            resolve_dual_output_routing(&master, "iem"),
            (true, SecondaryA2Source::Silent)
        );

        // Secondary (Speakers): A1 silent, A2 plays audition mix.
        master.dual_output_mode = DualOutputMode::Secondary;
        assert_eq!(
            resolve_dual_output_routing(&master, "iem"),
            (false, SecondaryA2Source::Audition)
        );

        // Both: BOTH A1 and A2 play audition mix simultaneously.
        master.dual_output_mode = DualOutputMode::Both;
        assert_eq!(
            resolve_dual_output_routing(&master, "iem"),
            (true, SecondaryA2Source::Audition)
        );

        // If A2 is the same device as A1 (or unset), never silence A1.
        assert_eq!(
            resolve_dual_output_routing(&master, "speakers"),
            (true, SecondaryA2Source::IndependentA2)
        );
        master.a2.output_device_id = None;
        master.dual_output_mode = DualOutputMode::Secondary;
        assert_eq!(
            resolve_dual_output_routing(&master, "iem"),
            (true, SecondaryA2Source::IndependentA2)
        );

        // Voicemeeter mode (`dual_output_mirror_audition == false`): independent A2 bus routing.
        master.a2.output_device_id = Some("speakers".into());
        master.dual_output_mirror_audition = false;
        master.dual_output_mode = DualOutputMode::Secondary;
        assert_eq!(
            resolve_dual_output_routing(&master, "iem"),
            (true, SecondaryA2Source::IndependentA2)
        );
    }

    #[test]
    fn meters_changed_skips_idle_noise_and_fires_on_visible_deltas() {
        use crate::domain::models::ChannelMeter;

        let id = ChannelId::new();
        let make = |ts: u64, peak: f32, clip: bool, gr: f32| MeterSnapshot {
            timestamp_ms: ts,
            active: true,
            channels: vec![ChannelMeter {
                channel_id: id,
                reading: MeterReading {
                    peak_left_db: peak,
                    peak_right_db: peak,
                    rms_left_db: peak,
                    rms_right_db: peak,
                    clipping: clip,
                    gate_open: false,
                    comp_gain_reduction_db: gr,
                },
            }],
            monitor_master: MeterReading::default(),
            stream_master: MeterReading::default(),
            custom_mix_meters: Vec::new(),
            master_spectrum: SpectrumData::default(),
            selected_spectrum: SpectrumData::default(),
        };

        let silent = make(10, -96.0, false, 0.0);
        // First publish transitions from inactive -> active.
        assert!(meters_changed(&inactive_snapshot(), &silent));
        // Timestamp-only or sub-floor noise jitter must not wake UI/WS subscribers.
        assert!(!meters_changed(&silent, &make(200, -96.0, false, 0.0)));
        assert!(!meters_changed(&silent, &make(300, -61.5, false, 0.0)));
        assert!(!meters_changed(&silent, &make(350, -59.9, false, 0.0)));
        assert!(meters_changed(&silent, &make(400, -59.7, false, 0.0)));
        // Sub-floor spectrum noise (< -64 dBFS) or < 0.30 dB jitter stays suppressed.
        let mut spec_subfloor = silent.clone();
        spec_subfloor.master_spectrum.bands_db[10] = -65.0;
        assert!(!meters_changed(&silent, &spec_subfloor));
        let mut spec_tiny = silent.clone();
        spec_tiny.master_spectrum.bands_db[10] = -63.8;
        assert!(!meters_changed(&silent, &spec_tiny));
        // Visible spectrum movement (>= 0.30 dB above -64 dBFS) fires immediately.
        let mut spec_visible = silent.clone();
        spec_visible.selected_spectrum.bands_db[18] = -20.0;
        assert!(meters_changed(&silent, &spec_visible));
        // Visible signal, clipping, or compressor GR changes must publish immediately.
        assert!(meters_changed(&silent, &make(500, -40.0, false, 0.0)));
        assert!(meters_changed(&silent, &make(500, -96.0, true, 0.0)));
        assert!(meters_changed(&silent, &make(500, -96.0, false, -1.5)));
    }

    #[test]
    fn jitter_queue_prefills_decays_smoothly_and_crossfades_overflow() {
        let mut q = JitterQueue::with_capacity(4_096);
        let target = 64usize;
        let mut out_l = [0.0f32; 32];
        let mut out_r = [0.0f32; 32];

        // Below target pre-fill: stays unprimed and emits silence without draining.
        for _ in 0..32 {
            q.l.push_back(0.8);
            q.r.push_back(0.8);
        }
        q.pop_into(&mut out_l, &mut out_r, target);
        assert!(!q.primed);
        assert_eq!(q.l.len(), 32);
        assert!(out_l.iter().all(|&s| s == 0.0));

        // Once filled to target, primes and outputs audio cleanly.
        for _ in 0..32 {
            q.l.push_back(0.8);
            q.r.push_back(0.8);
        }
        q.pop_into(&mut out_l, &mut out_r, target);
        assert!(q.primed);
        assert!(out_l.iter().all(|&s| (s - 0.8).abs() < 1e-6));

        // Underrun decays smoothly (~0.94x) instead of hard-dropping to 0.0, and unprimes.
        let mut big_l = [0.0f32; 64];
        let mut big_r = [0.0f32; 64];
        q.pop_into(&mut big_l, &mut big_r, target);
        assert!(!q.primed);
        assert!((big_l[31] - 0.8).abs() < 1e-6);
        assert!(
            (big_l[32] - 0.8 * 0.94).abs() < 1e-5,
            "first underrun sample must decay smoothly, got {}",
            big_l[32]
        );
        assert!(big_l[63] < big_l[32] && big_l[63] > 0.0);

        // Overflow (> target * 3) trims back to target with a 32-sample crossfade.
        q.clear();
        for _ in 0..100 {
            q.l.push_back(0.2);
            q.r.push_back(0.2);
        }
        for _ in 0..150 {
            q.l.push_back(0.9);
            q.r.push_back(0.9);
        }
        q.pop_into(&mut out_l, &mut out_r, target);
        assert!(q.primed);
        assert_eq!(q.l.len(), target - 32);
        // First sample blends from old head (0.2), rising smoothly toward new tail (0.9).
        assert!((out_l[0] - 0.2).abs() < 1e-5);
        assert!(out_l[16] > 0.45 && out_l[16] < 0.65);
        assert!(out_l[31] > 0.85);
    }

    #[cfg(windows)]
    #[test]
    fn wasapi_probe_and_list_do_not_poison_caller_com_apartment() {
        let handle = std::thread::Builder::new()
            .name("audiorist-com-sta-regression".to_owned())
            .spawn(|| {
                let _ = wasapi_available();
                let _ = WasapiAudioBackend::new().list_devices();
                let hr = wasapi::initialize_sta();
                assert!(
                    hr.is_ok(),
                    "caller thread COM apartment was poisoned (expected STA init to succeed, got HRESULT {hr:?})"
                );
            })
            .expect("spawn COM STA regression thread");
        handle.join().expect("COM STA regression thread panicked");
    }

    #[test]
    fn listening_routing_follows_active_mix_and_silences_other_physical_outputs() {
        use crate::domain::models::{AuditionMode, CustomMixState};

        let mut state = MixerState::empty();
        state.master.dual_output_mirror_audition = true;
        state.master.dual_output_mode = DualOutputMode::Primary;
        state.master.monitor.output_device_id = Some("speakers".into());
        state.master.stream.output_device_id = Some("focusrite".into()); // physical IEM on B1

        let micfx_id = MixId::new_v4();
        let hp_id = MixId::new_v4();
        state.custom_mixes = vec![
            CustomMixState {
                id: micfx_id,
                name: "MicFX".into(),
                kind: MixKind::Virtual,
                output_device_id: Some("vbcable".into()),
                gain_db: 0.0,
                muted: false,
                color_accent: "#F97316".into(),
            },
            CustomMixState {
                id: hp_id,
                name: "Headphones".into(),
                kind: MixKind::Hardware,
                output_device_id: Some("usb-hp".into()),
                gain_db: 0.0,
                muted: false,
                color_accent: "#8B5CF6".into(),
            },
        ];

        let slots = [
            (OutputSource::Bus(BananaBus::B1), false), // physical Focusrite
            (OutputSource::Mix(micfx_id), true),       // virtual MicFX
            (OutputSource::Mix(hp_id), false),         // physical USB Headphones
        ];

        // 1. Listening to My Mix (A1): primary plays, physical B1 & Headphones silent, virtual MicFX live.
        state.master.audition_mode = AuditionMode::Monitor;
        state.master.monitor_output_mix = OutputBus::Monitor;
        state.master.audition_custom_mix_id = None;
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::Audition,
                vec![
                    SecondaryFeed::Silent,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::Silent,
                ]
            )
        );

        // 2. Listening to IEM (physical B1): primary (Speakers) silenced, Focusrite plays B1, virtual MicFX live.
        state.master.audition_mode = AuditionMode::Stream;
        state.master.monitor_output_mix = OutputBus::Stream;
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::Silent,
                vec![
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::Silent,
                ]
            )
        );

        // 3. Listening to Both Mixes with physical B1 (Speakers + Focusrite IEM): BOTH play their own mixes
        //    simultaneously, virtual MicFX keeps streaming, unrelated physical Headphones stay silent.
        state.master.audition_mode = AuditionMode::Both;
        state.master.monitor_output_mix = OutputBus::Monitor;
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::OwnMonitor,
                vec![
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::Silent,
                ]
            )
        );

        // 3b. Listening to Both Mixes when B1 is virtual (e.g. OBS VB-Cable): primary plays combined Audition,
        //     virtual B1 keeps streaming its own Stream mix.
        let virtual_b1_slots = [
            (OutputSource::Bus(BananaBus::B1), true),
            (OutputSource::Mix(micfx_id), true),
        ];
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &virtual_b1_slots),
            (
                PrimaryFeed::Audition,
                vec![SecondaryFeed::OwnSource, SecondaryFeed::OwnSource]
            )
        );

        // 3c. Listening to Both Mixes with a 3rd physical A2 mirroring A1 + physical B1 on Focusrite:
        //     A1 + A2 carry My Mix while Focusrite carries IEM.
        state.master.a2.output_device_id = Some("desk-monitors".into());
        state.master.dual_output_mode = DualOutputMode::Both;
        let three_out_slots = [
            (OutputSource::Bus(BananaBus::A2), false),
            (OutputSource::Bus(BananaBus::B1), false),
        ];
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &three_out_slots),
            (
                PrimaryFeed::OwnMonitor,
                vec![SecondaryFeed::Monitor, SecondaryFeed::OwnSource]
            )
        );
        state.master.a2.output_device_id = None;
        state.master.dual_output_mode = DualOutputMode::Primary;

        // 4. Listening to Headphones (physical custom mix): primary & Focusrite silenced, Headphones plays, virtual MicFX live.
        state.master.audition_custom_mix_id = Some(hp_id);
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::Silent,
                vec![
                    SecondaryFeed::Silent,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::OwnSource,
                ]
            )
        );

        // 5. Listening to virtual MicFX: primary previews MicFX, virtual MicFX keeps streaming, physical outs silent.
        state.master.audition_custom_mix_id = Some(micfx_id);
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::Audition,
                vec![
                    SecondaryFeed::Silent,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::Silent,
                ]
            )
        );

        // 6. Voicemeeter mode (`dual_output_mirror_audition == false`): every output plays independently
        //    on its own bus (`PrimaryFeed::OwnMonitor`), never bleeding stale Wave Link audition state.
        state.master.audition_mode = AuditionMode::Stream;
        state.master.audition_custom_mix_id = Some(micfx_id);
        state.master.dual_output_mirror_audition = false;
        assert_eq!(
            resolve_listening_routing(&state, "speakers", &slots),
            (
                PrimaryFeed::OwnMonitor,
                vec![
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::OwnSource,
                    SecondaryFeed::OwnSource,
                ]
            )
        );
    }

    #[test]
    fn secondary_targets_ignores_stale_audition_in_voicemeeter_mode() {
        use crate::domain::models::{AuditionMode, CustomMixState};

        let mut state = MixerState::empty();
        state.master.dual_output_mirror_audition = false;
        state.master.a2.output_device_id = Some("speakers".into());
        state.master.stream.output_device_id = Some("speakers".into());
        let mix_id = MixId::new_v4();
        state.custom_mixes.push(CustomMixState {
            id: mix_id,
            name: "Karaoke".into(),
            kind: MixKind::Hardware,
            output_device_id: Some("speakers".into()),
            gain_db: 0.0,
            muted: false,
            color_accent: "#F97316".into(),
        });
        state.master.audition_mode = AuditionMode::Stream;
        state.master.audition_custom_mix_id = Some(mix_id);
        assert_eq!(
            secondary_targets(&state, "focusrite"),
            vec![(OutputSource::Bus(BananaBus::A2), "speakers".to_owned())]
        );
    }

    #[test]
    fn secondary_targets_prioritizes_active_audition_mix_on_shared_device() {
        use crate::domain::models::CustomMixState;

        let mut state = MixerState::empty();
        state.master.a2.output_device_id = Some("speakers".into());
        let mix_id = MixId::new_v4();
        state.custom_mixes.push(CustomMixState {
            id: mix_id,
            name: "Karaoke".into(),
            kind: MixKind::Hardware,
            output_device_id: Some("speakers".into()),
            gain_db: 0.0,
            muted: false,
            color_accent: "#F97316".into(),
        });
        state.master.audition_custom_mix_id = Some(mix_id);
        assert_eq!(
            secondary_targets(&state, "focusrite"),
            vec![(OutputSource::Mix(mix_id), "speakers".to_owned())]
        );

        // When Listening to Both Mixes and B1 + A2 share the same non-primary device, B1 wins.
        state.master.audition_custom_mix_id = None;
        state.master.audition_mode = crate::domain::models::AuditionMode::Both;
        state.master.stream.output_device_id = Some("speakers".into());
        assert_eq!(
            secondary_targets(&state, "focusrite"),
            vec![(OutputSource::Bus(BananaBus::B1), "speakers".to_owned())]
        );
    }

    #[test]
    fn all_outputs_loopback_exclusion_blocks_stream_and_custom_mix_outputs() {
        use crate::domain::models::{AudioSource, CustomMixState};

        let mut state = MixerState::empty();
        state.master.monitor.output_device_id = Some("speakers".into());
        state.master.stream.output_device_id = Some("focusrite".into());
        state.custom_mixes.push(CustomMixState {
            id: MixId::new_v4(),
            name: "MicFX".into(),
            kind: MixKind::Virtual,
            output_device_id: Some("vbcable".into()),
            gain_db: 0.0,
            muted: false,
            color_accent: "#F97316".into(),
        });

        let outputs = collect_all_output_device_ids(&state, "speakers");
        assert!(outputs.contains("speakers"));
        assert!(outputs.contains("focusrite"));
        assert!(outputs.contains("vbcable"));

        // If OS default playback is Focusrite (B1) or vbcable (MicFX), System must use ExcludeSelf.
        assert_eq!(
            choose_system_loopback_strategy_for_outputs(Some("focusrite"), &outputs),
            SystemLoopbackStrategy::ExcludeSelfProcessLoopback
        );
        assert_eq!(
            choose_system_loopback_strategy_for_outputs(Some("vbcable"), &outputs),
            SystemLoopbackStrategy::ExcludeSelfProcessLoopback
        );
        assert_eq!(
            choose_system_loopback_strategy_for_outputs(Some("clean-sys-sink"), &outputs),
            SystemLoopbackStrategy::DefaultEndpointLoopback
        );

        let app_on_cable = AudioSource::Application {
            process_name: "Spotify.exe".into(),
            pid: None,
            isolated_device_id: Some("vbcable".into()),
            isolated_device_name: None,
        };
        assert!(rebind_on_outputs_change(&app_on_cable, &outputs));
        assert!(rebind_on_outputs_change(
            &AudioSource::LoopbackDevice {
                device_id: "focusrite".into()
            },
            &outputs
        ));
    }

    #[test]
    fn low_latency_mic_jitter_limits_bypass_20ms_cushion() {
        use crate::domain::models::{ChannelConfig, ChannelState};

        let (norm_target, norm_limit) = capture_jitter_limits(48_000, 256, false);
        let (low_target, low_limit) = capture_jitter_limits(48_000, 256, true);
        assert!(norm_target >= 960, "normal cushion should be ~20 ms");
        assert!(
            low_target <= 256 && low_limit < norm_target && low_limit < norm_limit,
            "low-latency mic path must drop well below normal 20 ms cushion: target={low_target}, limit={low_limit}"
        );

        let mut ch = ChannelState::from_config(
            ChannelConfig {
                name: "Mic".into(),
                kind: ChannelKind::Mic,
                input_device_id: None,
                color_accent: None,
                source: None,
            },
            0,
        );
        assert!(!is_low_latency_mic_channel(&ch));
        ch.dsp_chain.anti_feedback.enabled = true;
        ch.dsp_chain.anti_feedback.low_latency_mic = true;
        assert!(is_low_latency_mic_channel(&ch));
        ch.dsp_chain.dsp_bypass = true;
        assert!(!is_low_latency_mic_channel(&ch));
    }

    #[test]
    fn interleave_format_encodes_all_exclusive_wire_formats_safely() {
        let l = [1.0f32, -1.0, 0.0, f32::NAN];
        let r = [-0.5f32, 2.0, 0.5, f32::INFINITY];
        let mut buf = Vec::new();

        interleave_format(&mut buf, &l, &r, RenderWireFormat::F32);
        assert_eq!(buf.len(), 4 * 8);
        assert_eq!(f32::from_le_bytes(buf[0..4].try_into().unwrap()), 1.0);
        assert_eq!(f32::from_le_bytes(buf[24..28].try_into().unwrap()), 0.0); // NaN -> 0

        interleave_format(&mut buf, &l, &r, RenderWireFormat::I32);
        assert_eq!(buf.len(), 4 * 8);
        assert_eq!(
            i32::from_le_bytes(buf[0..4].try_into().unwrap()),
            2_147_483_647
        );

        interleave_format(&mut buf, &l, &r, RenderWireFormat::I24In32);
        assert_eq!(buf.len(), 4 * 8);
        assert_eq!(
            i32::from_le_bytes(buf[0..4].try_into().unwrap()),
            8_388_607 << 8
        );

        interleave_format(&mut buf, &l, &r, RenderWireFormat::I24Packed);
        assert_eq!(buf.len(), 4 * 6);
        assert_eq!(&buf[0..3], &8_388_607i32.to_le_bytes()[..3]);

        interleave_format(&mut buf, &l, &r, RenderWireFormat::I16);
        assert_eq!(buf.len(), 4 * 4);
        assert_eq!(i16::from_le_bytes(buf[0..2].try_into().unwrap()), 32_767);
        assert_eq!(i16::from_le_bytes(buf[6..8].try_into().unwrap()), 32_767); // 2.0 clamped
        assert_eq!(i16::from_le_bytes(buf[12..14].try_into().unwrap()), 0); // NaN -> 0
    }

    #[test]
    fn secondary_pacer_absorbs_crystal_drift_smoothly_without_step_clicks() {
        let buf = 2_048; // ~42.7 ms @ 48 kHz
        let block = 256;
        let target = secondary_target_padding(48_000, block, buf);
        assert!(
            target >= 720 && target <= buf / 2,
            "target padding should give solid >10 ms wake armor inside 42 ms buffer, got {target}"
        );

        let mut pacer = SecondaryPacer::new();
        let mut out_l = Vec::with_capacity(2_048);
        let mut out_r = Vec::with_capacity(2_048);

        // 1. Steady state inside deadband: 100% bit-exact unity passthrough.
        let sine = |start: usize, len: usize| -> Vec<f32> {
            (0..len)
                .map(|k| {
                    (2.0 * std::f32::consts::PI * 1_500.0 * (start + k) as f32 / 48_000.0).sin()
                        * 0.6
                })
                .collect()
        };
        let b0 = sine(0, block);
        pacer.pace_block(&b0, &b0, target, buf, target, true, &mut out_l, &mut out_r);
        assert_eq!(out_l, b0, "steady state inside deadband must be bit-exact");

        // 2. Fast secondary DAC (low padding) + slow secondary DAC (high padding):
        //    output count adapts smoothly with ZERO step-discontinuity clicks across 80 blocks!
        let mut prev_sample = *out_l.last().unwrap();
        let max_expected_step = 0.6 * (2.0 * std::f32::consts::PI * 1_500.0 / 48_000.0) * 1.15;
        let mut expanded_total = 0usize;
        for blk in 1..40 {
            let sig = sine(blk * block, block);
            // Simulate fast DAC draining below target - deadband.
            pacer.pace_block(
                &sig,
                &sig,
                target / 4,
                buf,
                target,
                true,
                &mut out_l,
                &mut out_r,
            );
            expanded_total += out_l.len();
            for &s in &out_l {
                assert!(
                    (s - prev_sample).abs() <= max_expected_step,
                    "fast-clock ASRC step click detected: {} -> {} (diff {})",
                    prev_sample,
                    s,
                    (s - prev_sample).abs()
                );
                prev_sample = s;
            }
        }
        assert!(
            expanded_total > 39 * block,
            "fast-clock pacer must smoothly produce extra frames ({expanded_total} vs {})",
            39 * block
        );

        let mut compressed_total = 0usize;
        for blk in 40..80 {
            let sig = sine(blk * block, block);
            // Simulate slow DAC piling up near 80% buffer.
            pacer.pace_block(
                &sig,
                &sig,
                (buf * 4) / 5,
                buf,
                target,
                true,
                &mut out_l,
                &mut out_r,
            );
            compressed_total += out_l.len();
            for &s in &out_l {
                assert!(
                    (s - prev_sample).abs() <= max_expected_step,
                    "slow-clock ASRC step click detected: {} -> {} (diff {})",
                    prev_sample,
                    s,
                    (s - prev_sample).abs()
                );
                prev_sample = s;
            }
        }
        assert!(
            compressed_total < 40 * block,
            "slow-clock pacer must smoothly compress frames ({compressed_total} vs {})",
            40 * block
        );

        // 3. Complete underrun (`padding == 0`): prepends smooth decay AND fades audio back in click-free.
        let b80 = sine(80 * block, block);
        pacer.pace_block(&b80, &b80, 0, buf, target, true, &mut out_l, &mut out_r);
        assert!(out_l.len() > block && out_l.len() <= buf);
        for &s in &out_l {
            assert!(
                (s - prev_sample).abs() <= max_expected_step.max(0.15),
                "underrun recovery click detected: {} -> {}",
                prev_sample,
                s
            );
            prev_sample = s;
        }
    }

    #[test]
    fn loopback_jitter_limits_tighter_than_usb_mic_and_asrc_eliminates_clicks() {
        let (usb_target, usb_limit) = capture_jitter_limits(48_000, 256, false);
        let (loop_target, loop_limit) = loopback_jitter_limits(48_000, 256);
        assert!(
            loop_target < usb_target && loop_limit < usb_limit,
            "software loopback should use tighter latency bounds than USB mic: loop=({loop_target},{loop_limit}) usb=({usb_target},{usb_limit})"
        );
        assert!(is_software_loopback_source(
            &crate::domain::models::AudioSource::DefaultSystemLoopback
        ));
        assert!(!is_software_loopback_source(
            &crate::domain::models::AudioSource::DefaultInput
        ));

        // Simulate a capture clock running 0.25% faster than render on a 2 kHz sine wave:
        // JitterQueue must absorb drift via smooth fractional ASRC with zero step clicks.
        let mut q = JitterQueue::with_capacity(4_096);
        let target = 256;
        let limit = 1_024;
        let mut out_l = [0.0f32; 64];
        let mut out_r = [0.0f32; 64];
        let mut sample_idx = 0usize;
        let push_sine = |q: &mut JitterQueue, count: usize, idx: &mut usize| {
            for _ in 0..count {
                let v = (2.0 * std::f32::consts::PI * 2_000.0 * *idx as f32 / 48_000.0).sin() * 0.7;
                q.l.push_back(v);
                q.r.push_back(v);
                *idx += 1;
            }
        };
        push_sine(&mut q, target + 220, &mut sample_idx);
        let max_step = 0.7 * (2.0 * std::f32::consts::PI * 2_000.0 / 48_000.0) * 1.15;
        let mut prev: Option<f32> = None;
        for blk in 0..80 {
            // Fast capture: push 64 samples plus 1 extra every 5th block (~0.3% fast).
            push_sine(&mut q, if blk % 5 == 0 { 65 } else { 64 }, &mut sample_idx);
            q.pop_into_with_limit(&mut out_l, &mut out_r, target, limit);
            for &s in &out_l {
                if let Some(p) = prev {
                    assert!(
                        (s - p).abs() <= max_step,
                        "JitterQueue ASRC step click on fast capture: {p} -> {s} (diff {})",
                        (s - p).abs()
                    );
                }
                prev = Some(s);
            }
        }
        assert!(
            q.l.len() < limit,
            "ASRC drift compensation must stabilize queue well below overflow_limit (got {})",
            q.l.len()
        );
    }

    #[test]
    fn capture_plan_deduplicates_loopback_devices_and_prevents_retry_spin() {
        use crate::domain::models::AudioSource;
        use CaptureDecision::*;

        let outputs = std::collections::HashSet::from(["render-a1".to_owned()]);
        let loopback_a = AudioSource::LoopbackDevice {
            device_id: "vm-vaio".into(),
        };
        let loopback_b = AudioSource::LoopbackDevice {
            device_id: "vm-aux".into(),
        };

        let plan = resolve_capture_plan(
            &[
                loopback_a.clone(),
                loopback_a.clone(),
                loopback_a.clone(),
                loopback_b.clone(),
            ],
            Some("speakers"),
            &outputs,
        );
        assert_eq!(
            plan,
            vec![Allow, SuppressedDuplicate, SuppressedDuplicate, Allow]
        );
        assert!(slot_is_unresolved(false, &loopback_a, false));
        assert!(!slot_is_unresolved(false, &loopback_a, true));

        #[cfg(windows)]
        {
            let suppressed_slot = CaptureSlot {
                source: loopback_a.clone(),
                stream: None,
                pid: None,
                bound_default_render_id: None,
                suppressed_duplicate: true,
                queue: JitterQueue::with_capacity(64),
            };
            assert!(!suppressed_slot.unresolved());
            let active_slot = CaptureSlot {
                source: loopback_a,
                stream: None,
                pid: None,
                bound_default_render_id: None,
                suppressed_duplicate: false,
                queue: JitterQueue::with_capacity(64),
            };
            assert!(active_slot.unresolved());
        }
    }

    #[test]
    fn capture_plan_deduplicates_system_loopback_and_shared_default_endpoint() {
        use crate::domain::models::AudioSource;
        use CaptureDecision::*;

        let outputs = std::collections::HashSet::from(["render-a1".to_owned()]);
        let default_loop = AudioSource::LoopbackDevice {
            device_id: "sys-sink".into(),
        };
        let other_loop = AudioSource::LoopbackDevice {
            device_id: "aux-sink".into(),
        };

        // Duplicate DefaultSystemLoopback under DefaultEndpointLoopback & ExcludeSelfProcessLoopback.
        assert_eq!(
            resolve_capture_plan(
                &[
                    AudioSource::DefaultSystemLoopback,
                    AudioSource::DefaultSystemLoopback
                ],
                Some("sys-sink"),
                &outputs,
            ),
            vec![Allow, SuppressedDuplicate]
        );
        assert_eq!(
            resolve_capture_plan(
                &[
                    AudioSource::DefaultSystemLoopback,
                    AudioSource::DefaultSystemLoopback
                ],
                Some("render-a1"),
                &outputs,
            ),
            vec![Allow, SuppressedDuplicate]
        );

        // DefaultSystemLoopback first -> LoopbackDevice on the same default endpoint is suppressed.
        assert_eq!(
            resolve_capture_plan(
                &[
                    AudioSource::DefaultSystemLoopback,
                    default_loop.clone(),
                    other_loop.clone(),
                ],
                Some("sys-sink"),
                &outputs,
            ),
            vec![Allow, SuppressedDuplicate, Allow]
        );

        // LoopbackDevice on default endpoint first -> DefaultSystemLoopback is suppressed.
        assert_eq!(
            resolve_capture_plan(
                &[default_loop, AudioSource::DefaultSystemLoopback, other_loop,],
                Some("sys-sink"),
                &outputs,
            ),
            vec![Allow, SuppressedDuplicate, Allow]
        );
    }

    #[test]
    fn capture_plan_deduplicates_app_stems_and_refuses_active_output_loopback() {
        use crate::domain::models::AudioSource;
        use CaptureDecision::*;

        let outputs = std::collections::HashSet::from(["render-a1".to_owned(), "obs-b1".into()]);
        let app = |name: &str| AudioSource::Application {
            process_name: name.into(),
            pid: None,
            isolated_device_id: None,
            isolated_device_name: None,
        };

        assert_eq!(
            resolve_capture_plan(
                &[
                    app("Spotify.exe"),
                    app("spotify"),
                    app("SPOTIFY.EXE"),
                    app("Discord.exe"),
                ],
                Some("sys-sink"),
                &outputs,
            ),
            vec![Allow, SuppressedDuplicate, SuppressedDuplicate, Allow]
        );

        let output_loop = AudioSource::LoopbackDevice {
            device_id: "obs-b1".into(),
        };
        assert_eq!(
            resolve_capture_plan(
                std::slice::from_ref(&output_loop),
                Some("sys-sink"),
                &outputs
            ),
            vec![RefusedOutputLoopback]
        );
        assert!(!slot_is_unresolved(false, &output_loop, true));
    }

    #[test]
    fn secondary_pacer_crossfades_cleanly_to_and_from_silent() {
        let buf = 2_048;
        let block = 256;
        let target = secondary_target_padding(48_000, block, buf);
        let mut pacer = SecondaryPacer::new();
        let mut out_l = Vec::with_capacity(2_048);
        let mut out_r = Vec::with_capacity(2_048);

        let sine: Vec<f32> = (0..block)
            .map(|k| (2.0 * std::f32::consts::PI * 1_500.0 * (k + 9) as f32 / 48_000.0).sin() * 0.6)
            .collect();
        pacer.pace_block(
            &sine, &sine, target, buf, target, true, &mut out_l, &mut out_r,
        );
        assert_eq!(out_l, sine);
        let mut prev = *out_l.last().unwrap();
        assert!(prev.abs() > 0.3);

        // Switch to silence with 64-sample crossfade: smooth ramp with zero pop, exact 0.0 after.
        let silence = vec![0.0f32; block];
        pacer.trigger_crossfade(64);
        pacer.pace_block(
            &silence, &silence, target, buf, target, true, &mut out_l, &mut out_r,
        );
        assert_eq!(out_l.len(), block);
        let max_fade_step = prev.abs() / 64.0 + 1e-4;
        for &s in &out_l[..64] {
            assert!(
                (s - prev).abs() <= max_fade_step,
                "fade-to-silent step click: {prev} -> {s}"
            );
            prev = s;
        }
        assert!(out_l[64..].iter().all(|&s| s == 0.0));

        // Switch back from silence to a peak-starting cosine wave: smooth ramp up, exact steady state.
        let cosine: Vec<f32> = (0..block)
            .map(|k| (2.0 * std::f32::consts::PI * 1_500.0 * k as f32 / 48_000.0).cos() * 0.6)
            .collect();
        pacer.trigger_crossfade(64);
        pacer.pace_block(
            &cosine, &cosine, target, buf, target, true, &mut out_l, &mut out_r,
        );
        assert_eq!(out_l.len(), block);
        assert_eq!(out_l[0], 0.0);
        prev = 0.0;
        let max_cos_step =
            0.6 * (2.0 * std::f32::consts::PI * 1_500.0 / 48_000.0) + (0.6 / 64.0) + 1e-3;
        for &s in &out_l {
            assert!(
                (s - prev).abs() <= max_cos_step,
                "fade-from-silent step click: {prev} -> {s}"
            );
            prev = s;
        }
        assert_eq!(&out_l[64..], &cosine[64..]);

        // NaN/Inf cursor guard resets cleanly to finite output.
        pacer.read_pos = f64::NAN;
        pacer.step = f64::INFINITY;
        pacer.pace_block(
            &cosine, &cosine, target, buf, target, true, &mut out_l, &mut out_r,
        );
        assert!(!out_l.is_empty() && out_l.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn primary_crossfader_ramps_smoothly_on_feed_or_target_switch() {
        let mut xf = PrimaryCrossfader::new();
        let mut l = vec![0.8f32; 128];
        let mut r = vec![-0.8f32; 128];

        // Prime initial steady state on Monitor audition.
        xf.apply_in_place(
            PrimaryFeed::Audition,
            AuditionTarget::Monitor,
            &mut l,
            &mut r,
        );
        assert!(l[64..].iter().all(|&s| (s - 0.8).abs() < 1e-6));

        // Switch AuditionTarget -> Stream with inverted polarity (-0.8 / +0.8): smooth 64-sample ramp.
        l.fill(-0.8);
        r.fill(0.8);
        xf.apply_in_place(
            PrimaryFeed::Audition,
            AuditionTarget::Stream,
            &mut l,
            &mut r,
        );
        assert!((l[0] - 0.8).abs() < 1e-6);
        assert!((r[0] + 0.8).abs() < 1e-6);
        let mut prev_l = l[0];
        for &s in &l[1..64] {
            assert!((s - prev_l).abs() <= (1.6 / 64.0) + 1e-4);
            assert!(s <= prev_l);
            prev_l = s;
        }
        assert!(l[64..].iter().all(|&s| (s + 0.8).abs() < 1e-6));
        assert!(r[64..].iter().all(|&s| (s - 0.8).abs() < 1e-6));

        // Switch PrimaryFeed -> Silent: ramps smoothly to 0.0.
        l.fill(0.0);
        r.fill(0.0);
        xf.apply_in_place(PrimaryFeed::Silent, AuditionTarget::Stream, &mut l, &mut r);
        assert!((l[0] + 0.8).abs() < 1e-6);
        assert!(l[64..].iter().all(|&s| s == 0.0));

        // Switch PrimaryFeed -> OwnMonitor: ramps smoothly from 0.0 to 0.5.
        l.fill(0.5);
        r.fill(0.5);
        xf.apply_in_place(
            PrimaryFeed::OwnMonitor,
            AuditionTarget::Stream,
            &mut l,
            &mut r,
        );
        assert_eq!(l[0], 0.0);
        assert!(l[32] > 0.2 && l[32] < 0.3);
        assert!(l[64..].iter().all(|&s| (s - 0.5).abs() < 1e-6));
    }

    #[test]
    fn jitter_queue_lazy_alloc_release_and_settled_silent() {
        let mut q = JitterQueue::empty();
        assert_eq!(q.l.capacity(), 0);
        assert_eq!(q.r.capacity(), 0);
        assert!(q.is_settled_silent());

        q.ensure_capacity(512);
        assert!(q.l.capacity() >= 512);
        assert!(q.r.capacity() >= 512);
        assert!(q.is_settled_silent());

        for _ in 0..64 {
            q.l.push_back(0.5);
            q.r.push_back(0.5);
        }
        assert!(!q.is_settled_silent());

        let mut out_l = [0.0f32; 32];
        let mut out_r = [0.0f32; 32];
        q.pop_into(&mut out_l, &mut out_r, 64);
        assert!(!q.is_settled_silent());

        q.release();
        assert_eq!(q.l.capacity(), 0);
        assert_eq!(q.r.capacity(), 0);
        assert!(q.is_settled_silent());
    }

    #[test]
    fn supervisor_backoff_progression_and_instant_stop_wakeup() {
        assert_eq!(HUNG_CLOCK_TIMEOUT_LIMIT, 15);
        assert_eq!(next_reconnect_backoff_ms(250), 500);
        assert_eq!(next_reconnect_backoff_ms(500), 1_000);
        assert_eq!(next_reconnect_backoff_ms(1_000), 2_000);
        assert_eq!(next_reconnect_backoff_ms(2_000), 2_000);

        let backend = WasapiAudioBackend::new();
        assert_eq!(backend.reconnect_count(), 0);

        let stop = Arc::new(AtomicBool::new(false));
        let stop_notify = Arc::new((Mutex::new(false), std::sync::Condvar::new()));

        assert!(!wait_backoff_or_stop(
            &stop,
            &stop_notify,
            std::time::Duration::from_millis(10)
        ));

        // Immediate stop when already signaled returns in < 50ms even with a 5s duration.
        {
            let mut stopped = stop_notify.0.lock().unwrap();
            *stopped = true;
            stop_notify.1.notify_all();
        }
        let t_pre = std::time::Instant::now();
        assert!(wait_backoff_or_stop(
            &stop,
            &stop_notify,
            std::time::Duration::from_secs(5)
        ));
        assert!(t_pre.elapsed() < std::time::Duration::from_millis(50));

        // Concurrent Condvar wakeup cancels a 5s backoff sleep promptly.
        {
            let mut stopped = stop_notify.0.lock().unwrap();
            *stopped = false;
        }
        let stop2 = Arc::clone(&stop);
        let notify2 = Arc::clone(&stop_notify);
        let t_start = std::time::Instant::now();
        let wake_thread = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(10));
            stop2.store(true, Ordering::SeqCst);
            let mut stopped = notify2.0.lock().unwrap();
            *stopped = true;
            notify2.1.notify_all();
        });
        assert!(wait_backoff_or_stop(
            &stop,
            &stop_notify,
            std::time::Duration::from_secs(5)
        ));
        assert!(
            t_start.elapsed() < std::time::Duration::from_millis(250),
            "expected prompt condvar wakeup, elapsed {:?}",
            t_start.elapsed()
        );
        wake_thread.join().unwrap();
    }
}
