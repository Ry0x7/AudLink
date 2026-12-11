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
    AudioAppInfo, AudioDeviceInfo, AudioEngineConfig, AudioEngineStatus, BananaBus, ChannelId,
    ChannelKind, DualOutputMode, MasterBusState, MeterReading, MeterSnapshot, MixId, MixerState,
    OutputBus, RecorderStatus, SoundPad, SpectrumData,
};
use crate::domain::ports::AudioBackend;
use crate::error::{AudLinkError, Result};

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
const SPECTRUM_DB_EPSILON: f32 = 1.0;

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
        || reading_changed(&prev.monitor_master, &next.monitor_master)
        || reading_changed(&prev.stream_master, &next.stream_master)
        || spectrum_changed(&prev.master_spectrum, &next.master_spectrum)
        || spectrum_changed(&prev.selected_spectrum, &next.selected_spectrum)
        || prev
            .channels
            .iter()
            .zip(&next.channels)
            .any(|(p, n)| p.channel_id != n.channel_id || reading_changed(&p.reading, &n.reading))
}

/// Jitter-buffer pre-fill & smooth drift controller for asynchronous USB capture clocks.
#[cfg(any(windows, test))]
struct JitterQueue {
    l: std::collections::VecDeque<f32>,
    r: std::collections::VecDeque<f32>,
    primed: bool,
    last_l: f32,
    last_r: f32,
}

#[cfg(any(windows, test))]
impl JitterQueue {
    fn with_capacity(cap: usize) -> Self {
        Self {
            l: std::collections::VecDeque::with_capacity(cap),
            r: std::collections::VecDeque::with_capacity(cap),
            primed: false,
            last_l: 0.0,
            last_r: 0.0,
        }
    }

    fn clear(&mut self) {
        self.l.clear();
        self.r.clear();
        self.primed = false;
        self.last_l = 0.0;
        self.last_r = 0.0;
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

    /// Pops `dst_l.len()` frames with ~20 ms pre-fill cushion, smooth underrun decay
    /// (zero hard zero-stuffing clicks), and 32-sample crossfade trim on fast-clock overflow.
    fn pop_into(&mut self, dst_l: &mut [f32], dst_r: &mut [f32], target: usize) {
        let target = target.max(32);
        let len = self.l.len().min(self.r.len());
        if len > target * 3 {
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
        }

        if !self.primed {
            if self.l.len().min(self.r.len()) >= target {
                self.primed = true;
            } else {
                for (dl, dr) in dst_l.iter_mut().zip(dst_r.iter_mut()) {
                    let (l, r) = self.decay_step();
                    *dl = l;
                    *dr = r;
                }
                return;
            }
        }

        for (dl, dr) in dst_l.iter_mut().zip(dst_r.iter_mut()) {
            match (self.l.pop_front(), self.r.pop_front()) {
                (Some(sl), Some(sr)) => {
                    self.last_l = sl;
                    self.last_r = sr;
                    *dl = sl;
                    *dr = sr;
                }
                _ => {
                    self.primed = false;
                    let (l, r) = self.decay_step();
                    *dl = l;
                    *dr = r;
                }
            }
        }
    }
}

/// WASAPI-backed `AudioBackend`. On non-Windows targets it enumerates nothing
/// and `start` fails cleanly (see `create_audio_backend` fallback).
pub struct WasapiAudioBackend {
    meter_tx: watch::Sender<MeterSnapshot>,
    producer: Mutex<Option<rtrb::Producer<MixerState>>>,
    cached_state: Mutex<Option<MixerState>>,
    config: Mutex<AudioEngineConfig>,
    running: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    xrun_count: Arc<AtomicU64>,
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
        self.stop_flag.store(true, Ordering::SeqCst);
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
            cached_state: Mutex::new(None),
            config: Mutex::new(AudioEngineConfig::default()),
            running: Arc::new(AtomicBool::new(false)),
            stop_flag: Arc::new(AtomicBool::new(false)),
            xrun_count: Arc::new(AtomicU64::new(0)),
            thread: Mutex::new(None),
            recorder: Arc::new(RecorderController::new()),
            extras: Arc::new(BackendExtras::new(&AudioEngineConfig::default())),
        }
    }

    /// Validates that a WASAPI enumerator can be created on this machine.
    pub fn try_new() -> Result<Self> {
        if !wasapi_available() {
            return Err(AudLinkError::AudioBackend(
                "WASAPI device enumeration unavailable".to_owned(),
            ));
        }
        Ok(Self::new())
    }

    pub fn xrun_count(&self) -> u64 {
        self.xrun_count.load(Ordering::Relaxed)
    }

    fn join_thread(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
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
        let stop = Arc::clone(&self.stop_flag);
        let running = Arc::clone(&self.running);
        let xrun = Arc::clone(&self.xrun_count);
        let meter_tx = self.meter_tx.clone();
        let recorder = Arc::clone(&self.recorder);
        let extras = Arc::clone(&self.extras);
        running.store(true, Ordering::SeqCst);
        let (init_tx, init_rx) = std::sync::mpsc::channel::<std::result::Result<(), String>>();
        let handle = std::thread::spawn(move || {
            worker_main(
                consumer, config, state, stop, running, xrun, meter_tx, init_tx, recorder, extras,
            );
        });
        if let Ok(mut slot) = self.thread.lock() {
            *slot = Some(handle);
        }
        match init_rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(msg)) => {
                self.join_thread();
                Err(AudLinkError::AudioBackend(msg))
            }
            Err(_) => {
                self.join_thread();
                Err(AudLinkError::AudioBackend(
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
        AudioEngineStatus {
            running: self.running.load(Ordering::SeqCst),
            backend_name: "wasapi".to_owned(),
            sample_rate: config.sample_rate,
            buffer_frames: config.buffer_frames,
            xrun_count: self.xrun_count.load(Ordering::Relaxed),
        }
    }

    fn start_recording(&self, source_bus: OutputBus) -> Result<RecorderStatus> {
        let sample_rate = self
            .config
            .lock()
            .map(|c| c.sample_rate)
            .unwrap_or_default();
        self.recorder.start(source_bus, sample_rate)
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
        if pid == 0 {
            return Ok(None);
        }
        let devices = self.list_devices()?;
        let Some(sink) = app_routing::pick_virtual_sink_for_app(
            &devices,
            used_device_ids,
            app_name,
            channel_kind,
        ) else {
            return Ok(None);
        };
        match app_routing::set_app_output_endpoint(pid, &sink.id) {
            Ok(()) => Ok(Some((sink.id, sink.name))),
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
        app_routing::reset_app_output_endpoint(pid)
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
        .name("audlink-wasapi-probe".to_owned())
        .spawn(move || {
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
    _running: Arc<AtomicBool>,
    _xrun: Arc<AtomicU64>,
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
    state: MixerState,
    stop: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    xrun: Arc<AtomicU64>,
    meter_tx: watch::Sender<MeterSnapshot>,
    init_tx: std::sync::mpsc::Sender<std::result::Result<(), String>>,
    recorder: Arc<RecorderController>,
    extras: Arc<BackendExtras>,
) {
    let _ = wasapi::initialize_mta();
    // The tap is handed over once here and returned at teardown: no locks in the loop.
    let mut tap = recorder.take_tap();
    let result: std::result::Result<(), String> = run_stream(
        &mut consumer,
        &config,
        state,
        &stop,
        &xrun,
        &meter_tx,
        &init_tx,
        &mut tap,
        &extras,
    );
    if let Some(tap) = tap {
        recorder.restore_tap(tap);
    }
    running.store(false, Ordering::SeqCst);
    // If initialization already reported success, `init_tx` is disconnected and
    // this send is a no-op; a post-init failure still lands in `start` if it is
    // somehow still waiting.
    let _ = init_tx.send(result);
}

/// Where a secondary render stream takes its samples from.
#[derive(Debug, Clone, Copy, PartialEq)]
enum OutputSource {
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

/// Secondary render endpoints: A2/A3/B1/B2 and custom mixes with an assigned
/// device, skipping the primary (A1) endpoint and duplicates (first one wins).
#[cfg_attr(not(windows), allow(dead_code))]
fn secondary_targets(state: &MixerState, primary_id: &str) -> Vec<(OutputSource, String)> {
    let buses = [BananaBus::A2, BananaBus::A3, BananaBus::B1, BananaBus::B2].map(|b| {
        (
            OutputSource::Bus(b),
            state.master.bus(b).output_device_id.as_deref(),
        )
    });
    let mixes = state
        .custom_mixes
        .iter()
        .map(|m| (OutputSource::Mix(m.id), m.output_device_id.as_deref()));
    let mut out: Vec<(OutputSource, String)> = Vec::new();
    for (source, id) in buses.into_iter().chain(mixes) {
        match id {
            Some(id) if !id.is_empty() && id != primary_id && !out.iter().any(|(_, d)| d == id) => {
                out.push((source, id.to_owned()));
            }
            _ => {}
        }
    }
    out
}

/// How often unresolved sources/outputs are retried and app PIDs re-checked.
#[cfg(windows)]
const REBIND_TICK: std::time::Duration = std::time::Duration::from_secs(2);

#[cfg(windows)]
fn interleave(buf: &mut Vec<u8>, l: &[f32], r: &[f32]) {
    buf.clear();
    for (a, b) in l.iter().zip(r) {
        buf.extend_from_slice(&a.to_le_bytes());
        buf.extend_from_slice(&b.to_le_bytes());
    }
}

#[cfg(windows)]
struct RenderStream {
    device_id: String,
    client: wasapi::AudioClient,
    render: wasapi::AudioRenderClient,
}

#[cfg(windows)]
impl RenderStream {
    /// Initializes float-stereo render on `device`; the caller attaches an event
    /// handle (event modes) and then calls `start`.
    fn open(
        device: &wasapi::Device,
        format: &wasapi::WaveFormat,
        mode: wasapi::StreamMode,
    ) -> std::result::Result<Self, wasapi::WasapiError> {
        let mut client = device.get_iaudioclient()?;
        client.initialize_client(format, wasapi::Direction::Render, mode, None)?;
        let render = client.get_audiorenderclient()?;
        Ok(Self {
            device_id: device.get_id()?,
            client,
            render,
        })
    }

    /// Primes the endpoint buffer with silence, then starts playback.
    fn start(&self) -> std::result::Result<(), wasapi::WasapiError> {
        let frames = self.client.get_available_space_in_frames()? as usize;
        self.render.write_to_device(&vec![0u8; frames * 8], None)?;
        self.client.start_stream()
    }

    /// Writes as much of `l`/`r` as fits now; never blocks (clock-drift overflow is dropped).
    fn write_available(
        &self,
        l: &[f32],
        r: &[f32],
        buf: &mut Vec<u8>,
    ) -> std::result::Result<(), wasapi::WasapiError> {
        let n = (self.client.get_available_space_in_frames()? as usize).min(l.len());
        interleave(buf, &l[..n], &r[..n]);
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
/// unresolved (device missing, app not running) and is retried on the tick.
#[cfg(windows)]
struct CaptureSlot {
    source: crate::domain::models::AudioSource,
    stream: Option<super::process_loopback::CaptureStream>,
    /// PID a process-loopback stream is bound to, for exit detection.
    pid: Option<u32>,
    queue: JitterQueue,
}

#[cfg(windows)]
impl CaptureSlot {
    fn unresolved(&self) -> bool {
        self.stream.is_none() && self.source != crate::domain::models::AudioSource::None
    }
}

#[cfg(windows)]
struct OutputSlot {
    source: OutputSource,
    device_id: String,
    stream: Option<RenderStream>,
}

#[cfg(windows)]
struct RenderCtx {
    enumerator: wasapi::DeviceEnumerator,
    sample_rate: u32,
    buffer_hns: i64,
    format: wasapi::WaveFormat,
    /// Endpoint id the primary (A1) stream plays on.
    primary_id: String,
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
    let mode = if config.exclusive_mode {
        StreamMode::EventsExclusive {
            period_hns: buffer_hns,
        }
    } else {
        StreamMode::EventsShared {
            autoconvert: true, // sets AUTOCONVERTPCM | SRC_DEFAULT_QUALITY
            buffer_duration_hns: buffer_hns,
        }
    };
    let stream = RenderStream::open(&device, format, mode).map_err(|e| e.to_string())?;
    let event = stream
        .client
        .set_get_eventhandle()
        .map_err(|e| e.to_string())?;
    stream.start().map_err(|e| e.to_string())?;
    Ok((stream, event))
}

#[cfg(windows)]
fn open_output(ctx: &RenderCtx, device_id: &str) -> Option<RenderStream> {
    let device = ctx.enumerator.get_device(device_id).ok()?;
    let mode = wasapi::StreamMode::PollingShared {
        autoconvert: true,
        buffer_duration_hns: (ctx.buffer_hns * 4).max(300_000),
    };
    let stream = RenderStream::open(&device, &ctx.format, mode).ok()?;
    stream.start().ok()?;
    Some(stream)
}

/// Opens one channel source; `None` = silent or unresolved right now. Loopback
/// of the primary output endpoint is refused: it would feed the monitor mix back in.
#[cfg(windows)]
fn open_source(
    ctx: &RenderCtx,
    source: &crate::domain::models::AudioSource,
    procs: &[super::app_discovery::ProcessEntry],
) -> Option<(super::process_loopback::CaptureStream, Option<u32>)> {
    use super::process_loopback::CaptureStream;
    use crate::domain::models::AudioSource;
    use wasapi::Direction;

    let open = |device: wasapi::Device| {
        if device.get_id().ok().as_deref() == Some(ctx.primary_id.as_str()) {
            return None;
        }
        CaptureStream::open_device(&device, ctx.sample_rate, ctx.buffer_hns).ok()
    };
    let stream = match source {
        AudioSource::None => None,
        AudioSource::DefaultInput => {
            open(ctx.enumerator.get_default_device(Direction::Capture).ok()?)
        }
        AudioSource::InputDevice { device_id } | AudioSource::LoopbackDevice { device_id } => {
            open(ctx.enumerator.get_device(device_id).ok()?)
        }
        AudioSource::DefaultSystemLoopback => CaptureStream::open_exclude_self(ctx.sample_rate)
            .ok()
            .or_else(|| open(ctx.enumerator.get_default_device(Direction::Render).ok()?)),
        AudioSource::Application {
            process_name,
            pid,
            isolated_device_id,
            ..
        } => {
            if let Some(dev_id) = isolated_device_id.as_deref().filter(|s| !s.is_empty()) {
                if let Some(stream) = ctx.enumerator.get_device(dev_id).ok().and_then(open) {
                    return Some((stream, None));
                }
            }
            let pid = super::app_discovery::resolve_pid(procs, process_name, *pid)?;
            let stream = CaptureStream::open_include_process(pid, ctx.sample_rate).ok()?;
            return Some((stream, Some(pid)));
        }
    };
    stream.map(|s| (s, None))
}

/// Hot-rebinds capture slots to `state`: changed sources reopen immediately; on
/// `tick`, unresolved sources are retried and app streams whose process exited
/// are released so a relaunched app is picked up by name.
#[cfg(windows)]
fn rebind_captures(slots: &mut [CaptureSlot], state: &MixerState, ctx: &RenderCtx, tick: bool) {
    use super::app_discovery::{is_running, snapshot_processes};
    use crate::domain::models::AudioSource;

    let mut open_now = [false; crate::domain::models::MAX_CHANNELS];
    for (i, slot) in slots.iter_mut().enumerate() {
        let want = state
            .channels
            .get(i)
            .map_or(&AudioSource::None, |c| &c.source);
        if slot.source != *want {
            slot.source = want.clone();
            slot.stream = None;
            slot.pid = None;
            slot.queue.clear();
            open_now[i] = true;
        } else {
            open_now[i] = tick && slot.unresolved();
        }
    }
    let check_bound = tick && slots.iter().any(|s| s.pid.is_some());
    let want_app = slots
        .iter()
        .zip(open_now)
        .any(|(s, o)| o && matches!(s.source, AudioSource::Application { .. }));
    let procs = if check_bound || want_app {
        snapshot_processes()
    } else {
        Vec::new()
    };
    for (i, slot) in slots.iter_mut().enumerate() {
        if let (true, Some(pid), AudioSource::Application { process_name, .. }) =
            (check_bound, slot.pid, &slot.source)
        {
            if !is_running(&procs, pid, process_name) {
                slot.stream = None;
                slot.pid = None;
                open_now[i] = true;
            }
        }
        if open_now[i] {
            if let Some((stream, pid)) = open_source(ctx, &slot.source, &procs) {
                slot.stream = Some(stream);
                slot.pid = pid;
            }
        }
    }
}

/// Reconciles secondary outputs with `state`; new targets open now, failed ones on `tick`.
#[cfg(windows)]
fn rebind_outputs(outputs: &mut Vec<OutputSlot>, state: &MixerState, ctx: &RenderCtx, tick: bool) {
    let targets = secondary_targets(state, &ctx.primary_id);
    outputs.retain(|o| {
        targets
            .iter()
            .any(|(s, d)| *s == o.source && *d == o.device_id)
    });
    for o in outputs.iter_mut().filter(|o| tick && o.stream.is_none()) {
        o.stream = open_output(ctx, &o.device_id);
    }
    for (source, device_id) in targets {
        if !outputs
            .iter()
            .any(|o| o.source == source && o.device_id == device_id)
        {
            let stream = open_output(ctx, &device_id);
            outputs.push(OutputSlot {
                source,
                device_id,
                stream,
            });
        }
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn run_stream(
    consumer: &mut rtrb::Consumer<MixerState>,
    config: &AudioEngineConfig,
    mut state: MixerState,
    stop: &AtomicBool,
    xrun: &AtomicU64,
    meter_tx: &watch::Sender<MeterSnapshot>,
    init_tx: &std::sync::mpsc::Sender<std::result::Result<(), String>>,
    tap: &mut Option<super::recorder::RecorderTap>,
    extras: &BackendExtras,
) -> std::result::Result<(), String> {
    use std::time::Instant;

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
    let mut ctx = RenderCtx {
        enumerator,
        sample_rate: sr,
        buffer_hns,
        format,
        primary_id: primary.device_id.clone(),
    };
    let queue_cap = sr as usize / 5;
    let jitter_target = (sr as usize / 50).max(frames * 2);
    let mut slots: Vec<CaptureSlot> = (0..MAX_CHANNELS)
        .map(|_| CaptureSlot {
            source: AudioSource::None,
            stream: None,
            pid: None,
            queue: JitterQueue::with_capacity(queue_cap),
        })
        .collect();
    let mut outputs: Vec<OutputSlot> = Vec::with_capacity(4 + MAX_CUSTOM_MIXES);
    rebind_captures(&mut slots, &state, &ctx, false);
    rebind_outputs(&mut outputs, &state, &ctx, false);
    let _ = init_tx.send(Ok(()));

    let mut engine = AudioMixerEngine::with_config(config);
    extras.attach(&mut engine);
    engine.set_state(&state);
    let mut input_l: Vec<Vec<f32>> = vec![vec![0.0; frames]; MAX_CHANNELS];
    let mut input_r: Vec<Vec<f32>> = vec![vec![0.0; frames]; MAX_CHANNELS];
    let mut out_l = vec![0.0f32; frames];
    let mut out_r = vec![0.0f32; frames];
    let mut stream_l = vec![0.0f32; frames];
    let mut stream_r = vec![0.0f32; frames];
    let silent_buf = vec![0.0f32; frames];
    let mut byte_buf: Vec<u8> = Vec::with_capacity(frames * 8);
    let mut publish_counter = 0u32;
    let mut next_tick = Instant::now() + REBIND_TICK;

    loop {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        // Drain latest mixer state without ever blocking, then hot-rebind.
        let mut latest: Option<MixerState> = None;
        while let Ok(s) = consumer.pop() {
            latest = Some(s);
        }
        if let Some(s) = latest {
            state = s;
            engine.set_state(&state);
            if state.master.monitor.output_device_id != primary_req {
                primary_req = state.master.monitor.output_device_id.clone();
                // On failure keep playing on the current endpoint.
                if let Ok((p, e)) = open_primary(
                    &ctx.enumerator,
                    primary_req.as_deref(),
                    config,
                    &ctx.format,
                    buffer_hns,
                ) {
                    ctx.primary_id = p.device_id.clone();
                    primary = p;
                    event = e;
                }
            }
            rebind_captures(&mut slots, &state, &ctx, false);
            rebind_outputs(&mut outputs, &state, &ctx, false);
        }
        let now = Instant::now();
        if now >= next_tick {
            next_tick = now + REBIND_TICK;
            if slots.iter().any(|s| s.unresolved() || s.pid.is_some())
                || outputs.iter().any(|o| o.stream.is_none())
            {
                rebind_captures(&mut slots, &state, &ctx, true);
                rebind_outputs(&mut outputs, &state, &ctx, true);
            }
        }

        // Non-blocking capture drain; a dead stream becomes unresolved (retried on tick).
        let drain_captures = |slots: &mut [CaptureSlot]| {
            for slot in slots.iter_mut() {
                if let Some(stream) = slot.stream.as_mut() {
                    if stream
                        .read_stereo_into(&mut slot.queue.l, &mut slot.queue.r)
                        .is_err()
                    {
                        slot.stream = None;
                        slot.pid = None;
                    }
                }
            }
        };
        drain_captures(&mut slots);

        match event.wait_for_event(200) {
            Ok(()) => {}
            Err(wasapi::WasapiError::EventTimeout) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                xrun.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            Err(e) => return Err(e.to_string()),
        }
        // Pull packets that arrived while waiting on the render event so jitter stays minimal.
        drain_captures(&mut slots);

        let available = primary
            .client
            .get_available_space_in_frames()
            .map_err(|e| e.to_string())? as usize;
        let mut written = 0usize;
        while written < available {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let n = (available - written).min(frames);
            let channel_count = state.channels.len().min(MAX_CHANNELS);
            for (i, slot) in slots.iter_mut().enumerate().take(channel_count) {
                slot.queue
                    .pop_into(&mut input_l[i][..n], &mut input_r[i][..n], jitter_target);
            }
            let inputs: [(&[f32], &[f32]); MAX_CHANNELS] =
                std::array::from_fn(|i| (&input_l[i][..n], &input_r[i][..n]));
            let snapshot = engine.process_block(
                &inputs[..channel_count],
                &mut out_l[..n],
                &mut out_r[..n],
                &mut stream_l[..n],
                &mut stream_r[..n],
            );
            if let Some(tap) = tap.as_mut() {
                tap.push_buses((&out_l[..n], &out_r[..n]), (&stream_l[..n], &stream_r[..n]));
            }
            let (primary_audible, a2_source) =
                resolve_dual_output_routing(&state.master, &ctx.primary_id);
            for o in outputs.iter_mut() {
                let Some(stream) = o.stream.as_ref() else {
                    continue;
                };
                let (l, r) = match o.source {
                    OutputSource::Bus(BananaBus::A2) => match a2_source {
                        SecondaryA2Source::IndependentA2 => engine.bus_output(BananaBus::A2),
                        SecondaryA2Source::Audition => engine.audition_output(),
                        SecondaryA2Source::Silent => (&silent_buf[..n], &silent_buf[..n]),
                    },
                    OutputSource::Bus(bus) => engine.bus_output(bus),
                    OutputSource::Mix(id) => match engine.custom_mix_output(id) {
                        Some(block) => block,
                        None => continue,
                    },
                };
                if stream.write_available(l, r, &mut byte_buf).is_err() {
                    o.stream = None;
                }
            }
            if primary_audible {
                engine.audition_into(&mut out_l[..n], &mut out_r[..n]);
                interleave(&mut byte_buf, &out_l[..n], &out_r[..n]);
            } else {
                interleave(&mut byte_buf, &silent_buf[..n], &silent_buf[..n]);
            }
            primary
                .render
                .write_to_device(&byte_buf, None)
                .map_err(|e| e.to_string())?;
            written += n;

            publish_counter += 1;
            if publish_counter >= 3 {
                publish_counter = 0;
                meter_tx.send_if_modified(|current| {
                    if meters_changed(current, &snapshot) {
                        *current = snapshot;
                        true
                    } else {
                        false
                    }
                });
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
        // Sub-floor spectrum noise (< -64 dBFS) or < 1.0 dB jitter stays suppressed.
        let mut spec_subfloor = silent.clone();
        spec_subfloor.master_spectrum.bands_db[10] = -65.0;
        assert!(!meters_changed(&silent, &spec_subfloor));
        let mut spec_tiny = silent.clone();
        spec_tiny.master_spectrum.bands_db[10] = -63.5;
        assert!(!meters_changed(&silent, &spec_tiny));
        // Visible spectrum movement (>= 1.0 dB above -64 dBFS) fires immediately.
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
            .name("audlink-com-sta-regression".to_owned())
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
}
