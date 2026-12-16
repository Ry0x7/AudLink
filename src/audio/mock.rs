//! Deterministic `MockAudioBackend`: synthesized signals, manual-step rendering,
//! and an optional paced render thread (only while running; joined on stop/Drop).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::watch;
use uuid::Uuid;

use crate::domain::models::{
    AudioAppInfo, AudioDeviceInfo, AudioDirection, AudioEngineConfig, AudioEngineStatus,
    AudioSource, ChannelId, ChannelKind, EndpointAppSession, MeterSnapshot, MixerState, OutputBus,
    RecorderStatus, RecordingSource, SoundPad, WavBitDepth, DEFAULT_BUFFER_FRAMES,
    DEFAULT_SAMPLE_RATE, MAX_CHANNELS,
};
use crate::domain::ports::AudioBackend;
use crate::error::{AudTatoError, Result};

use super::app_discovery::process_stem;
use super::extras::BackendExtras;
use super::mixer_engine::AudioMixerEngine;
use super::recorder::{RecorderController, RecorderTap};

struct MockInner {
    running: bool,
    config: AudioEngineConfig,
    state: MixerState,
    engine: AudioMixerEngine,
    phases: [f64; MAX_CHANNELS],
    sample_count: u64,
    channels_synthesized: Vec<Vec<f32>>,
    channels_synthesized_r: Vec<Vec<f32>>,
    tap: Option<RecorderTap>,
    /// Mock "Windows default playback" output device id.
    default_output_id: String,
}

impl MockInner {
    fn new() -> Self {
        Self {
            default_output_id: "mock-headphones".to_owned(),
            running: false,
            config: AudioEngineConfig::default(),
            state: MixerState::default_studio(),
            engine: AudioMixerEngine::new(DEFAULT_SAMPLE_RATE, DEFAULT_BUFFER_FRAMES),
            phases: [0.0; MAX_CHANNELS],
            sample_count: 0,
            channels_synthesized: vec![vec![0.0; DEFAULT_BUFFER_FRAMES as usize]; MAX_CHANNELS],
            channels_synthesized_r: vec![vec![0.0; DEFAULT_BUFFER_FRAMES as usize]; MAX_CHANNELS],
            tap: None,
        }
    }
}

/// Base oscillator frequency per channel kind (deterministic per-kind timbre).
fn kind_freq(kind: ChannelKind) -> f64 {
    match kind {
        ChannelKind::System => 440.0,
        ChannelKind::Game => 220.0,
        ChannelKind::Music => 330.0,
        ChannelKind::VoiceChat => 294.0,
        ChannelKind::Browser => 554.0,
        ChannelKind::Sfx => 880.0,
        ChannelKind::Mic => 185.0,
        ChannelKind::Aux => 392.0,
        ChannelKind::Custom => 440.0,
    }
}

/// Deterministic, hardware-free audio backend for headless runs and tests.
///
/// `new()` is manual-step mode: no threads are spawned and
/// `render_block_deterministic` advances exact frame counts, so two backends fed
/// identical call sequences produce bit-identical blocks. `new_paced()` instead
/// launches a lightweight thread on `start()` that renders one buffer then sleeps
/// for exactly that buffer's duration, publishing meters at ~30 Hz (joined on
/// `stop()`/`Drop`). The `create_audio_backend` factory uses paced mode.
pub struct MockAudioBackend {
    inner: Arc<Mutex<MockInner>>,
    meter_tx: watch::Sender<MeterSnapshot>,
    stop_flag: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    paced: bool,
    recorder: RecorderController,
    extras: BackendExtras,
    app_sessions: Mutex<Vec<EndpointAppSession>>,
}

impl Default for MockAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for MockAudioBackend {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Ok(mut slot) = self.thread.lock() {
            if let Some(handle) = slot.take() {
                let _ = handle.join();
            }
        }
    }
}

impl MockAudioBackend {
    pub fn new() -> Self {
        Self::with_paced(false)
    }

    /// Paced mode: `start()` runs a real-time-paced render thread.
    pub fn new_paced() -> Self {
        Self::with_paced(true)
    }

    pub fn with_paced(paced: bool) -> Self {
        let (meter_tx, _rx) = watch::channel(MeterSnapshot {
            timestamp_ms: 0,
            active: false,
            channels: Vec::new(),
            monitor_master: Default::default(),
            stream_master: Default::default(),
            custom_mix_meters: Vec::new(),
            master_spectrum: Default::default(),
            selected_spectrum: Default::default(),
        });
        let recorder = RecorderController::new();
        let mut inner = MockInner::new();
        inner.tap = recorder.take_tap();
        let session = |pid, process_name: &str, display_name: &str, volume| EndpointAppSession {
            endpoint_id: "mock-headphones".to_owned(),
            pid,
            process_name: process_name.to_owned(),
            display_name: display_name.to_owned(),
            volume,
            muted: false,
            active: true,
        };
        let app_sessions = vec![
            session(4_300, "chrome.exe", "Chrome", 0.90),
            session(4_100, "Discord.exe", "Discord", 0.85),
            session(4_500, "obs64.exe", "OBS Studio", 1.0),
            session(4_200, "Spotify.exe", "Spotify", 0.65),
        ];
        Self {
            inner: Arc::new(Mutex::new(inner)),
            meter_tx,
            stop_flag: Arc::new(AtomicBool::new(false)),
            thread: Mutex::new(None),
            paced,
            recorder,
            extras: BackendExtras::new(&AudioEngineConfig::default()),
            app_sessions: Mutex::new(app_sessions),
        }
    }

    /// Writes tape recordings into `dir` instead of the default data directory.
    pub fn with_recordings_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        let recorder = RecorderController::with_dir(dir);
        let tap = recorder.take_tap();
        self.inner.lock().unwrap_or_else(|e| e.into_inner()).tap = tap;
        self.recorder = recorder;
        self
    }

    /// Synthesizes `frames` of deterministic per-channel signal into `inner`
    /// scratch and mixes one block. Caller must hold the lock and be running.
    fn render_locked(inner: &mut MockInner, frames: usize) -> (Vec<f32>, Vec<f32>, MeterSnapshot) {
        let sr = f64::from(inner.config.sample_rate.max(1));
        let channel_count = inner.state.channels.len().min(MAX_CHANNELS);
        for buf in inner
            .channels_synthesized
            .iter_mut()
            .chain(inner.channels_synthesized_r.iter_mut())
        {
            if buf.len() < frames {
                buf.resize(frames, 0.0);
            }
        }
        let active_synth_count = inner.state.channels[..channel_count]
            .iter()
            .filter(|c| {
                !matches!(c.source, AudioSource::None)
                    || c.route_to_monitor
                    || c.route_to_stream
                    || c.custom_sends.iter().any(|s| s.routed)
            })
            .count()
            .max(1);
        // Scale per-channel mock synth headroom by 1 / sqrt(active_channels) so single-channel
        // tests stay lively (~ -10 dBFS) while 4-6 routed strips summing onto B1/Stream never
        // falsely red-clip at unity gain.
        let amp_base = (0.36 / (active_synth_count as f64).sqrt()).clamp(0.12, 0.36);

        for idx in 0..channel_count {
            let ch = &inner.state.channels[idx];
            let has_any_route = ch.route_to_monitor
                || ch.route_to_stream
                || ch.custom_sends.iter().any(|s| s.routed);
            let (synth_l, synth_r) = (
                &mut inner.channels_synthesized[idx][..frames],
                &mut inner.channels_synthesized_r[idx][..frames],
            );
            if matches!(ch.source, AudioSource::None) && !has_any_route {
                synth_l.fill(0.0);
                synth_r.fill(0.0);
                continue;
            }
            let kind = ch.kind;
            let base = kind_freq(kind);
            let phase_step = 2.0 * std::f64::consts::PI * base / sr;
            let phase_step_r = phase_step * 1.003;
            let mut phase = inner.phases[idx];
            let mut phase_r = inner.phases[idx] + 0.35;
            for j in 0..frames {
                let t = (inner.sample_count + j as u64) as f64 / sr;
                let amp = amp_base * (0.8 + 0.2 * (2.0 * std::f64::consts::PI * 0.7 * t).sin());
                let l = amp * (phase.sin() + 0.3 * (2.0 * phase).sin() + 0.1 * (3.0 * phase).sin());
                let r = amp
                    * (phase_r.sin() + 0.3 * (2.0 * phase_r).sin() + 0.1 * (3.0 * phase_r).sin());
                synth_l[j] = (l * 0.72).clamp(-1.0, 1.0) as f32;
                synth_r[j] = (r * 0.72).clamp(-1.0, 1.0) as f32;
                phase += phase_step;
                phase_r += phase_step_r;
                if phase > 2.0 * std::f64::consts::PI * 1_000_000.0 {
                    phase %= 2.0 * std::f64::consts::PI;
                }
                if phase_r > 2.0 * std::f64::consts::PI * 1_000_000.0 {
                    phase_r %= 2.0 * std::f64::consts::PI;
                }
            }
            inner.phases[idx] = phase;
        }
        inner.sample_count += frames as u64;

        let inputs: Vec<(&[f32], &[f32])> = (0..channel_count)
            .map(|i| {
                (
                    &inner.channels_synthesized[i][..frames],
                    &inner.channels_synthesized_r[i][..frames],
                )
            })
            .collect();
        let mut monitor_l = vec![0.0; frames];
        let mut monitor_r = vec![0.0; frames];
        let mut stream_l = vec![0.0; frames];
        let mut stream_r = vec![0.0; frames];
        let snapshot = inner.engine.process_block(
            &inputs,
            &mut monitor_l,
            &mut monitor_r,
            &mut stream_l,
            &mut stream_r,
        );
        if let Some(tap) = inner.tap.as_mut() {
            let both = inner.engine.both_output();
            tap.push_mix_block(
                (&monitor_l, &monitor_r),
                (&stream_l, &stream_r),
                both,
                |id| inner.engine.custom_mix_output(id),
            );
        }
        // Physical monitor playback carries the auditioned bus (Monitor or Stream).
        let mut audition_l = vec![0.0; frames];
        let mut audition_r = vec![0.0; frames];
        inner.engine.audition_into(&mut audition_l, &mut audition_r);
        (audition_l, audition_r, snapshot)
    }

    fn publish_inactive(&self) {
        let snap = {
            let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            MeterSnapshot {
                timestamp_ms: 0,
                active: false,
                channels: inner
                    .state
                    .channels
                    .iter()
                    .map(|c| crate::domain::models::ChannelMeter {
                        channel_id: c.id,
                        reading: Default::default(),
                    })
                    .collect(),
                monitor_master: Default::default(),
                stream_master: Default::default(),
                custom_mix_meters: Vec::new(),
                master_spectrum: Default::default(),
                selected_spectrum: Default::default(),
            }
        };
        let _ = self.meter_tx.send(snap);
    }

    fn spawn_paced_thread(&self) {
        let inner = Arc::clone(&self.inner);
        let meter_tx = self.meter_tx.clone();
        let stop = Arc::clone(&self.stop_flag);
        self.stop_flag.store(false, Ordering::SeqCst);
        let handle = std::thread::spawn(move || {
            let mut publish_every = 0u8;
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let (frames, duration) = {
                    let guard = inner.lock().unwrap_or_else(|e| e.into_inner());
                    if !guard.running {
                        break;
                    }
                    (
                        guard.config.buffer_frames as usize,
                        Duration::from_secs_f64(
                            f64::from(guard.config.buffer_frames)
                                / f64::from(guard.config.sample_rate.max(1)),
                        ),
                    )
                };
                let snapshot = {
                    let mut guard = inner.lock().unwrap_or_else(|e| e.into_inner());
                    if !guard.running {
                        break;
                    }
                    Self::render_locked(&mut guard, frames).2
                };
                publish_every += 1;
                if publish_every >= 6 {
                    publish_every = 0;
                    let _ = meter_tx.send(snapshot);
                }
                std::thread::sleep(duration);
            }
        });
        if let Ok(mut slot) = self.thread.lock() {
            *slot = Some(handle);
        }
    }

    fn join_thread(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Ok(mut slot) = self.thread.lock() {
            if let Some(handle) = slot.take() {
                let _ = handle.join();
            }
        }
    }
}

impl AudioBackend for MockAudioBackend {
    fn backend_name(&self) -> &'static str {
        "mock"
    }

    fn list_audio_apps(&self) -> Result<Vec<AudioAppInfo>> {
        let app = |pid, process_name: &str, display_name: &str, active| AudioAppInfo {
            pid,
            process_name: process_name.to_owned(),
            display_name: display_name.to_owned(),
            has_active_audio_session: active,
        };
        Ok(vec![
            app(4_100, "Discord.exe", "Discord", true),
            app(4_200, "Spotify.exe", "Spotify", true),
            app(4_300, "chrome.exe", "Chrome", false),
            app(4_400, "VALORANT-Win64-Shipping.exe", "Valorant", false),
        ])
    }

    fn list_endpoint_app_sessions(&self) -> Result<Vec<EndpointAppSession>> {
        Ok(self
            .app_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    fn set_app_session_volume(
        &self,
        endpoint_id: &str,
        process_name: &str,
        pid: Option<u32>,
        volume: f32,
    ) -> Result<()> {
        let clamped = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            return Err(AudTatoError::validation(
                "volume",
                "must be a finite number",
            ));
        };
        let target_stem = process_stem(process_name);
        let mut sessions = self.app_sessions.lock().unwrap_or_else(|e| e.into_inner());
        for s in sessions.iter_mut() {
            if session_matches(s, endpoint_id, &target_stem, pid) {
                s.volume = clamped;
            }
        }
        Ok(())
    }

    fn set_app_session_mute(
        &self,
        endpoint_id: &str,
        process_name: &str,
        pid: Option<u32>,
        muted: bool,
    ) -> Result<()> {
        let target_stem = process_stem(process_name);
        let mut sessions = self.app_sessions.lock().unwrap_or_else(|e| e.into_inner());
        for s in sessions.iter_mut() {
            if session_matches(s, endpoint_id, &target_stem, pid) {
                s.muted = muted;
            }
        }
        Ok(())
    }

    fn list_devices(&self) -> Result<Vec<AudioDeviceInfo>> {
        let names: [(&str, &str, AudioDirection, bool, bool); 11] = [
            (
                "mock-mic",
                "MicrophoneFX (Elgato Wave:3)",
                AudioDirection::Input,
                true,
                true,
            ),
            (
                "mock-wave-link-system",
                "Wave Link System",
                AudioDirection::Input,
                false,
                true,
            ),
            (
                "mock-wave-link-game",
                "Wave Link Game",
                AudioDirection::Input,
                false,
                true,
            ),
            (
                "mock-wave-link-music",
                "Wave Link Music",
                AudioDirection::Input,
                false,
                true,
            ),
            (
                "mock-wave-link-voice-chat",
                "Wave Link Voice Chat",
                AudioDirection::Input,
                false,
                true,
            ),
            (
                "mock-wave-link-browser",
                "Wave Link Browser",
                AudioDirection::Input,
                false,
                true,
            ),
            (
                "mock-wave-link-sfx",
                "Wave Link SFX",
                AudioDirection::Input,
                false,
                true,
            ),
            (
                "mock-default-input",
                "Microphone Array (Realtek)",
                AudioDirection::Input,
                false,
                false,
            ),
            (
                "mock-headphones",
                "Headphones (USB Audio)",
                AudioDirection::Output,
                true,
                false,
            ),
            (
                "mock-speakers",
                "Speakers (Realtek)",
                AudioDirection::Output,
                false,
                false,
            ),
            (
                "mock-stream-output",
                "Wave Link Stream",
                AudioDirection::Output,
                false,
                true,
            ),
        ];
        let default_output_id = self
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .default_output_id
            .clone();
        Ok(names
            .into_iter()
            .map(
                |(id, name, direction, is_default, is_elgato_virtual)| AudioDeviceInfo {
                    id: id.to_owned(),
                    name: name.to_owned(),
                    direction,
                    is_default: match direction {
                        AudioDirection::Output => id == default_output_id,
                        AudioDirection::Input => is_default,
                    },
                    is_elgato_virtual,
                    sample_rate: DEFAULT_SAMPLE_RATE,
                    channels: 2,
                },
            )
            .collect())
    }

    fn set_default_playback_endpoint(&self, device_id: &str) -> Result<()> {
        let id = device_id.trim();
        if id.is_empty() {
            return Err(AudTatoError::validation("device_id", "must not be empty"));
        }
        let is_output = self
            .list_devices()?
            .iter()
            .any(|d| d.direction == AudioDirection::Output && d.id == id);
        if !is_output {
            return Err(AudTatoError::not_found("output device", id));
        }
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .default_output_id = id.to_owned();
        Ok(())
    }

    fn start(&self, config: &AudioEngineConfig, initial_state: &MixerState) -> Result<()> {
        self.extras.set_format(config)?;
        self.extras.sync_state(initial_state)?;
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.config = *config;
            inner.state = initial_state.clone();
            inner.engine = AudioMixerEngine::with_config(config);
            self.extras.attach(&mut inner.engine);
            inner.engine.set_state(initial_state);
            inner.running = true;
            inner.phases = [0.0; MAX_CHANNELS];
            inner.sample_count = 0;
        }
        // Join any previous paced thread before replacing it.
        self.join_thread();
        if self.paced {
            self.spawn_paced_thread();
        } else {
            // Manual-step mode: publish an active (silent) snapshot immediately;
            // subsequent `render_block_deterministic` calls publish live meters.
            let snap = {
                let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                MeterSnapshot {
                    timestamp_ms: 0,
                    active: true,
                    channels: inner
                        .state
                        .channels
                        .iter()
                        .map(|c| crate::domain::models::ChannelMeter {
                            channel_id: c.id,
                            reading: Default::default(),
                        })
                        .collect(),
                    monitor_master: Default::default(),
                    stream_master: Default::default(),
                    custom_mix_meters: Vec::new(),
                    master_spectrum: Default::default(),
                    selected_spectrum: Default::default(),
                }
            };
            let _ = self.meter_tx.send(snap);
        }
        Ok(())
    }

    fn stop(&self) -> Result<()> {
        {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.running = false;
        }
        self.join_thread();
        self.publish_inactive();
        Ok(())
    }

    fn reconfigure(&self, config: &AudioEngineConfig, state: &MixerState) -> Result<()> {
        self.extras.set_format(config)?;
        self.extras.sync_state(state)?;
        let was_running = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let was = inner.running;
            inner.config = *config;
            inner.state = state.clone();
            inner.engine.reconfigure(config);
            inner.engine.set_state(state);
            was
        };
        if was_running {
            self.join_thread();
            if self.paced {
                self.spawn_paced_thread();
            }
        }
        Ok(())
    }

    fn apply_mixer_state(&self, state: &MixerState) -> Result<()> {
        self.extras.sync_state(state)?;
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.state = state.clone();
        inner.engine.set_state(state);
        Ok(())
    }

    fn meter_snapshot(&self) -> MeterSnapshot {
        self.meter_tx.borrow().clone()
    }

    fn subscribe_meters(&self) -> watch::Receiver<MeterSnapshot> {
        self.meter_tx.subscribe()
    }

    fn status(&self) -> AudioEngineStatus {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        AudioEngineStatus {
            running: inner.running,
            backend_name: "mock".to_owned(),
            sample_rate: inner.config.sample_rate,
            buffer_frames: inner.config.buffer_frames,
            xrun_count: 0,
            exclusive_active: inner.config.exclusive_mode,
            output_format: if inner.config.exclusive_mode {
                "32-bit Float Exclusive".to_owned()
            } else {
                "32-bit Float Shared".to_owned()
            },
            virtual_mic_isolated: false,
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
            .inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .config
            .sample_rate;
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
}

impl MockAudioBackend {
    /// Manual deterministic step: renders exactly `frames` of synthesized,
    /// mixed audition output. Silence (with an inactive snapshot) while stopped.
    pub fn render_block_deterministic(&self, frames: usize) -> (Vec<f32>, Vec<f32>, MeterSnapshot) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !inner.running {
            let snapshot = MeterSnapshot {
                timestamp_ms: 0,
                active: false,
                channels: inner
                    .state
                    .channels
                    .iter()
                    .map(|c| crate::domain::models::ChannelMeter {
                        channel_id: c.id,
                        reading: Default::default(),
                    })
                    .collect(),
                monitor_master: Default::default(),
                stream_master: Default::default(),
                custom_mix_meters: Vec::new(),
                master_spectrum: Default::default(),
                selected_spectrum: Default::default(),
            };
            return (vec![0.0; frames], vec![0.0; frames], snapshot);
        }
        let (l, r, snapshot) = Self::render_locked(&mut inner, frames);
        drop(inner);
        let _ = self.meter_tx.send(snapshot.clone());
        (l, r, snapshot)
    }
}

fn session_matches(
    session: &EndpointAppSession,
    endpoint_id: &str,
    target_stem: &str,
    pid: Option<u32>,
) -> bool {
    let stem_matches =
        !target_stem.is_empty() && process_stem(&session.process_name) == target_stem;
    let pid_matches = pid.is_some_and(|p| p == session.pid)
        && (target_stem.is_empty() || process_stem(&session.process_name) == target_stem);
    session.endpoint_id == endpoint_id.trim() && (stem_matches || pid_matches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{ChannelConfig, ChannelKind, ChannelState};

    fn one_channel_state() -> MixerState {
        let mut s = MixerState::empty();
        s.channels = vec![ChannelState::from_config(
            ChannelConfig {
                name: "Mic".to_owned(),
                kind: ChannelKind::Mic,
                input_device_id: None,
                color_accent: None,
                source: None,
            },
            0,
        )];
        s.engine = AudioEngineConfig::default();
        s
    }

    #[test]
    fn deterministic_lifecycle() {
        let backend = MockAudioBackend::new();
        assert_eq!(backend.backend_name(), "mock");
        assert!(!backend.status().running);
        let devices = backend.list_devices().unwrap();
        assert!(devices.iter().any(|d| d.is_elgato_virtual));
        assert!(devices
            .iter()
            .any(|d| d.is_default && d.direction == AudioDirection::Output));

        // Silence before start.
        let (l, _r, snap) = backend.render_block_deterministic(256);
        assert!(l.iter().all(|x| *x == 0.0));
        assert!(!snap.active);

        let state = one_channel_state();
        backend
            .start(&AudioEngineConfig::default(), &state)
            .unwrap();
        assert!(backend.status().running);

        // Settle gain smoothing, then expect deterministic live signal.
        for _ in 0..20 {
            let _ = backend.render_block_deterministic(256);
        }
        let (l1, r1, snap1) = backend.render_block_deterministic(256);
        let peak = l1.iter().chain(&r1).map(|x| x.abs()).fold(0.0f32, f32::max);
        assert!(peak > 0.05, "synth peak {peak}");
        assert!(snap1.active);
        assert_eq!(snap1.channels.len(), 1);
        assert!(snap1.channels[0].reading.peak_left_db > -30.0);

        // Determinism of phase progression: identical fresh backend, identical first blocks.
        backend.stop().unwrap();
        assert!(!backend.status().running);
        let (l2, _r2, snap2) = backend.render_block_deterministic(256);
        assert!(l2.iter().all(|x| *x == 0.0) && !snap2.active);

        let other = MockAudioBackend::new();
        other.start(&AudioEngineConfig::default(), &state).unwrap();
        // Identical call sequence (20 settle blocks + compared block) on a
        // manual-step backend must reproduce the first backend bit-for-bit.
        for _ in 0..20 {
            let _ = other.render_block_deterministic(256);
        }
        let (ol, or_, _) = other.render_block_deterministic(256);
        other.stop().unwrap();
        assert_eq!(ol, l1);
        assert_eq!(or_, r1);
    }

    #[test]
    fn apply_and_reconfigure_while_running() {
        let backend = MockAudioBackend::new();
        let mut state = one_channel_state();
        backend
            .start(&AudioEngineConfig::default(), &state)
            .unwrap();
        state.channels[0].monitor_muted = true;
        backend.apply_mixer_state(&state).unwrap();
        for _ in 0..30 {
            let _ = backend.render_block_deterministic(256);
        }
        let (l, _r, _snap) = backend.render_block_deterministic(256);
        assert!(
            l.iter().all(|x| x.abs() < 0.01),
            "monitor-muted synth must be silent"
        );

        let big = AudioEngineConfig {
            sample_rate: 44_100,
            buffer_frames: 512,
            exclusive_mode: false,
            safe_buffer_mode: false,
        };
        backend.reconfigure(&big, &state).unwrap();
        assert_eq!(backend.status().sample_rate, 44_100);
        assert_eq!(backend.status().buffer_frames, 512);
        assert!(backend.status().running);
        backend.stop().unwrap();
        assert!(!backend.status().running);
    }

    #[test]
    fn set_default_playback_endpoint_moves_single_output_default() {
        let backend = MockAudioBackend::new();
        let default_outputs = |b: &MockAudioBackend| -> Vec<String> {
            b.list_devices()
                .unwrap()
                .into_iter()
                .filter(|d| d.is_default && d.direction == AudioDirection::Output)
                .map(|d| d.id)
                .collect()
        };
        assert_eq!(default_outputs(&backend), ["mock-headphones"]);

        backend
            .set_default_playback_endpoint("mock-speakers")
            .unwrap();
        assert_eq!(default_outputs(&backend), ["mock-speakers"]);
        // Input defaults are untouched.
        assert!(backend
            .list_devices()
            .unwrap()
            .iter()
            .any(|d| d.is_default && d.id == "mock-mic"));

        // Unknown, input-only, or empty ids are rejected and leave the default as-is.
        assert!(backend.set_default_playback_endpoint("mock-mic").is_err());
        assert!(backend.set_default_playback_endpoint("nope").is_err());
        assert!(backend.set_default_playback_endpoint("  ").is_err());
        assert_eq!(default_outputs(&backend), ["mock-speakers"]);
    }

    #[test]
    fn meter_subscription_receives_updates() {
        let backend = MockAudioBackend::new();
        let rx = backend.subscribe_meters();
        assert!(!rx.borrow().active);
        backend
            .start(&AudioEngineConfig::default(), &one_channel_state())
            .unwrap();
        for _ in 0..10 {
            let _ = backend.render_block_deterministic(256);
        }
        assert!(rx.borrow().active);
        assert!(backend.meter_snapshot().active);
        backend.stop().unwrap();
        assert!(!backend.meter_snapshot().active);
    }

    #[test]
    fn endpoint_app_sessions_list_and_mutate() {
        let backend = MockAudioBackend::new();
        let sessions = backend.list_endpoint_app_sessions().unwrap();
        assert_eq!(sessions.len(), 4);
        assert!(sessions.iter().all(|s| s.endpoint_id == "mock-headphones"));
        assert!(sessions.iter().any(|s| s.process_name == "Discord.exe"));
        assert!(sessions.iter().any(|s| s.process_name == "Spotify.exe"));
        assert!(sessions.iter().any(|s| s.process_name == "chrome.exe"));
        assert!(sessions.iter().any(|s| s.process_name == "obs64.exe"));

        // Mutate by stem (case-insensitive, without `.exe`) and by explicit PID.
        backend
            .set_app_session_volume("mock-headphones", "discord", None, 0.35)
            .unwrap();
        backend
            .set_app_session_mute("mock-headphones", "Spotify.exe", Some(4_200), true)
            .unwrap();

        let after = backend.list_endpoint_app_sessions().unwrap();
        let discord = after.iter().find(|s| s.pid == 4_100).unwrap();
        assert!((discord.volume - 0.35).abs() < 1e-6);
        assert!(!discord.muted);

        let spotify = after.iter().find(|s| s.pid == 4_200).unwrap();
        assert!((spotify.volume - 0.65).abs() < 1e-6);
        assert!(spotify.muted);
    }

    #[test]
    fn potato_preset_mock_meters_stay_below_clip_and_keep_unassigned_channels_silent() {
        let backend = MockAudioBackend::new();
        let devices = backend.list_devices().unwrap();
        let state = MixerState::voicemeeter_potato_preset(&devices);
        backend
            .start(&AudioEngineConfig::default(), &state)
            .unwrap();

        let mut max_b1_peak = f32::NEG_INFINITY;
        let mut any_b1_clip = false;
        let mut last_snap = None;
        for _ in 0..40 {
            let (_, _, snap) = backend.render_block_deterministic(256);
            max_b1_peak = max_b1_peak
                .max(snap.stream_master.peak_left_db)
                .max(snap.stream_master.peak_right_db);
            any_b1_clip |= snap.stream_master.clipping;
            last_snap = Some(snap);
        }
        backend.stop().unwrap();

        assert!(
            !any_b1_clip && max_b1_peak < -1.0,
            "default Potato mock B1 mix must stay cleanly below clip (got max {max_b1_peak:.1} dB, clipping={any_b1_clip})"
        );
        let snap = last_snap.unwrap();
        for ch in &state.channels {
            let meter = snap
                .channels
                .iter()
                .find(|m| m.channel_id == ch.id)
                .expect("meter present for channel");
            let has_route = ch.route_to_monitor
                || ch.route_to_stream
                || ch.custom_sends.iter().any(|s| s.routed);
            if matches!(ch.source, AudioSource::None) && !has_route {
                assert!(
                    meter.reading.peak_left_db <= -55.0 && meter.reading.peak_right_db <= -55.0,
                    "unassigned unrouted channel '{}' should stay silent in mock mode, got {:.1} dB",
                    ch.name,
                    meter.reading.peak_left_db
                );
            } else {
                assert!(
                    meter.reading.peak_left_db > -30.0 && !meter.reading.clipping,
                    "active channel '{}' should have clean live level, got {:.1} dB",
                    ch.name,
                    meter.reading.peak_left_db
                );
            }
        }
    }
}
