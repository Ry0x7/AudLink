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
    ChannelKind, EndpointAppSession, MeterReading, MeterSnapshot, MixerState, OutputBus,
    RecorderStatus, RecordingSource, SoundPad, SpectrumData, WavBitDepth,
};
use crate::domain::ports::AudioBackend;
use crate::error::{AudTatoError, Result};

use super::app_discovery;
use super::app_routing;
use super::elgato;
use super::extras::BackendExtras;
#[cfg(any(windows, test))]
use super::jitter::{
    effective_capture_jitter_limits, is_combo_headset_or_laptop_codec, is_low_latency_mic_channel,
    recommended_shared_render_buffer_hns, secondary_target_padding, JitterQueue, PrimaryCrossfader,
    SecondaryPacer,
};
use super::mixer_engine::AudioMixerEngine;
use super::mock::MockAudioBackend;
use super::recorder::RecorderController;
#[cfg(windows)]
use super::routing_plan::prefers_exclusive_isolation;
#[cfg(any(windows, test))]
use super::routing_plan::{
    choose_system_loopback_strategy_for_outputs, collect_all_output_device_ids,
    is_virtual_output_source, rebind_on_outputs_change, resolve_capture_plan_into,
    resolve_listening_routing_into, secondary_targets, slot_is_unresolved, CaptureDecision,
    OutputSource, PrimaryFeed, SecondaryFeed, SystemLoopbackStrategy,
};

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
        || (a.agc_gain_db - b.agc_gain_db).abs() >= GR_DB_EPSILON
        || (a.duck_gain_reduction_db - b.duck_gain_reduction_db).abs() >= GR_DB_EPSILON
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

/// What the render loop does after reopening the primary for a device or Discord Safe change.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrimaryReopen {
    /// Keep the current primary (nothing changed, or a transient failure we can ride out).
    Keep,
    /// Swap in the freshly opened stream.
    Install,
    /// Tear down and rebuild the whole stream stack: an in-place reopen can never succeed.
    RestartEngine,
}

/// `opened` is `(device_id, exclusive)` of the new stream, or `None` when `open_primary` failed.
/// Our own Exclusive stream keeps owning the endpoint until it is dropped, so a failed reopen
/// while `current_exclusive` would otherwise leave the engine stuck in Exclusive mode.
#[cfg(any(windows, test))]
fn plan_primary_reopen(
    current_id: &str,
    current_exclusive: bool,
    opened: Option<(&str, bool)>,
) -> PrimaryReopen {
    match opened {
        None if current_exclusive => PrimaryReopen::RestartEngine,
        None => PrimaryReopen::Keep,
        Some((id, excl)) if id != current_id || excl != current_exclusive => PrimaryReopen::Install,
        Some(_) => PrimaryReopen::Keep,
    }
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
            return Err(AudTatoError::AudioBackend(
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
            .name("audtato-wasapi-rt".to_owned())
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
                AudTatoError::AudioBackend(format!("failed to spawn WASAPI thread: {e}"))
            })?;
        if let Ok(mut slot) = self.thread.lock() {
            *slot = Some(handle);
        }
        match init_rx.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(msg)) => {
                self.join_thread();
                Err(AudTatoError::AudioBackend(msg))
            }
            Err(_) => {
                self.join_thread();
                Err(AudTatoError::AudioBackend(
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
        .name("audtato-wasapi-probe".to_owned())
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
            .name("audtato-rebind-watch".to_owned())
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
    /// All render endpoint ids AudTato currently outputs to (A1–B2 + custom mixes).
    /// Loopback of any of these is refused so AudTato never captures its own mic or mix.
    output_ids: std::collections::HashSet<String>,
}

#[cfg(windows)]
fn open_primary(
    enumerator: &wasapi::DeviceEnumerator,
    requested: Option<&str>,
    config: &AudioEngineConfig,
    format: &wasapi::WaveFormat,
    buffer_hns: i64,
    prefer_exclusive: bool,
) -> std::result::Result<(RenderStream, wasapi::Handle, bool), String> {
    use wasapi::{Direction, StreamMode};

    let device = match requested.filter(|id| !id.is_empty()) {
        Some(id) => enumerator
            .get_device(id)
            .or_else(|_| enumerator.get_default_device(Direction::Render)),
        None => enumerator.get_default_device(Direction::Render),
    }
    .map_err(|e| e.to_string())?;
    let render_name = device.get_friendlyname().unwrap_or_default();
    let capture_name = enumerator
        .get_default_device(Direction::Capture)
        .and_then(|d| d.get_friendlyname())
        .ok();
    let is_combo_laptop = is_combo_headset_or_laptop_codec(&render_name, capture_name.as_deref());
    let def_period_hns = device
        .get_iaudioclient()
        .and_then(|c| c.get_device_period())
        .map(|(def, _)| def)
        .unwrap_or(100_000);
    let safe_buf_hns = recommended_shared_render_buffer_hns(
        buffer_hns,
        def_period_hns,
        is_combo_laptop,
        config.safe_buffer_mode,
    );

    let stream = if prefer_exclusive {
        match RenderStream::open_exclusive(&device, config.sample_rate, buffer_hns, true) {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!(
                    "Exclusive mode unavailable on `{render_name}` ({err}); falling back to shared mode"
                );
                let mode = StreamMode::EventsShared {
                    autoconvert: true,
                    buffer_duration_hns: safe_buf_hns,
                };
                RenderStream::open_shared(&device, format, mode)
                    .or_else(|_| {
                        RenderStream::open_shared(
                            &device,
                            format,
                            StreamMode::EventsShared {
                                autoconvert: true,
                                buffer_duration_hns: buffer_hns,
                            },
                        )
                    })
                    .map_err(|e| e.to_string())?
            }
        }
    } else {
        let mode = StreamMode::EventsShared {
            autoconvert: true, // sets AUTOCONVERTPCM | SRC_DEFAULT_QUALITY
            buffer_duration_hns: safe_buf_hns,
        };
        RenderStream::open_shared(&device, format, mode)
            .or_else(|_| {
                RenderStream::open_shared(
                    &device,
                    format,
                    StreamMode::EventsShared {
                        autoconvert: true,
                        buffer_duration_hns: buffer_hns,
                    },
                )
            })
            .map_err(|e| e.to_string())?
    };
    let event = stream
        .client
        .set_get_eventhandle()
        .map_err(|e| e.to_string())?;
    stream.start().map_err(|e| e.to_string())?;
    Ok((stream, event, is_combo_laptop))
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
/// - Loopback of ANY endpoint AudTato renders to (`ctx.output_ids`) is strictly refused
///   so AudTato never captures its own mix or MicFX bus back into an input channel.
/// - `AudioSource::Application` ALWAYS prefers per-process loopback (`open_include_process`)
///   scoped strictly to that app's process tree (refusing `own_pid` and any ancestor),
///   even when `isolated_device_id` is set via `AudioPolicyConfig`: that way the app stays
///   isolated off speakers/System AND can never capture mic/other-app bleed from a shared
///   virtual cable like `CABLE Input`. Endpoint loopback is only used as a fallback when
///   the app IS running, `open_include_process` fails, and the sink is not an AudTato output.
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
            // it is separated from ALL AudTato outputs so neither AudTato nor isolated apps bleed.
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
            // to this single channel (not shared quarantine), and it is not an AudTato output.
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
    let mut prev_discord_safe = state.master.discord_stream_safe;
    let prefer_excl = |cfg: &AudioEngineConfig, st: &MixerState| {
        cfg.exclusive_mode || (st.master.discord_stream_safe && !cfg.safe_buffer_mode)
    };
    let (mut primary, mut event, mut is_combo_laptop) = open_primary(
        &enumerator,
        primary_req.as_deref(),
        config,
        &format,
        buffer_hns,
        prefer_excl(config, state),
    )?;
    telemetry.set_primary(primary.wire_format.label(), primary.exclusive);
    let mut safe_laptop_mode = config.safe_buffer_mode || is_combo_laptop;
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
    let queue_cap = sr as usize / 4;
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
            if state.master.monitor.output_device_id != primary_req
                || state.master.discord_stream_safe != prev_discord_safe
            {
                primary_req = state.master.monitor.output_device_id.clone();
                prev_discord_safe = state.master.discord_stream_safe;
                monitor_spec_dirty = true;
                let opened = open_primary(
                    &ctx.enumerator,
                    primary_req.as_deref(),
                    config,
                    &ctx.format,
                    buffer_hns,
                    prefer_excl(config, state),
                );
                let plan = plan_primary_reopen(
                    &ctx.primary_id,
                    primary.exclusive,
                    opened
                        .as_ref()
                        .ok()
                        .map(|(p, _, _)| (p.device_id.as_str(), p.exclusive)),
                );
                if plan == PrimaryReopen::RestartEngine {
                    // The outer loop drops every stream and reopens with the latest state.
                    return Err("primary output mode change needs a stream restart".to_owned());
                }
                // On failure keep playing on the current endpoint; BackgroundMonitor reattaches when ready.
                if let Ok((p, e, combo)) = opened {
                    is_combo_laptop = combo;
                    safe_laptop_mode = config.safe_buffer_mode || is_combo_laptop;
                    if plan == PrimaryReopen::Install {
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
                // Never keep a stale System strategy or a loopback of any active AudTato output.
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
                if let Ok((p, e, combo)) = open_primary(
                    &ctx.enumerator,
                    primary_req.as_deref(),
                    config,
                    &ctx.format,
                    buffer_hns,
                    prefer_excl(config, state),
                ) {
                    is_combo_laptop = combo;
                    safe_laptop_mode = config.safe_buffer_mode || is_combo_laptop;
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
                let (target, limit) = effective_capture_jitter_limits(
                    sr,
                    frames,
                    &slot.source,
                    low_lat,
                    safe_laptop_mode,
                );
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
    fn primary_reopen_restarts_when_own_exclusive_stream_blocks_the_reopen() {
        // Discord Safe off after it grabbed Exclusive: the shared reopen fails with DEVICE_IN_USE.
        assert_eq!(
            plan_primary_reopen("phones", true, None),
            PrimaryReopen::RestartEngine
        );
        // A shared primary that fails to reopen just keeps playing.
        assert_eq!(
            plan_primary_reopen("phones", false, None),
            PrimaryReopen::Keep
        );
        assert_eq!(
            plan_primary_reopen("phones", false, Some(("phones", true))),
            PrimaryReopen::Install
        );
        assert_eq!(
            plan_primary_reopen("phones", true, Some(("phones", false))),
            PrimaryReopen::Install
        );
        assert_eq!(
            plan_primary_reopen("phones", false, Some(("speakers", false))),
            PrimaryReopen::Install
        );
        assert_eq!(
            plan_primary_reopen("phones", false, Some(("phones", false))),
            PrimaryReopen::Keep
        );
    }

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
                    ..MeterReading::default()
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

    #[cfg(windows)]
    #[test]
    fn wasapi_probe_and_list_do_not_poison_caller_com_apartment() {
        let handle = std::thread::Builder::new()
            .name("audtato-com-sta-regression".to_owned())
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

    #[cfg(windows)]
    #[test]
    fn capture_slot_unresolved_respects_suppressed_duplicate() {
        use crate::domain::models::AudioSource;
        let loopback_a = AudioSource::LoopbackDevice {
            device_id: "vm-vaio".into(),
        };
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
