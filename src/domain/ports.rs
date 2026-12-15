use std::path::Path;

use tokio::sync::watch;
use uuid::Uuid;

use crate::domain::models::{
    AudioAppInfo, AudioDeviceInfo, AudioEngineConfig, AudioEngineStatus, ChannelId, ChannelKind,
    EndpointAppSession, MeterSnapshot, MixerState, OutputBus, Profile, ProfileSummary,
    RecorderStatus, RecordingSource, SoundPad, WavBitDepth,
};
use crate::error::{AudioristError, Result};

/// Domain-owned audio hardware/mock adapter contract.
///
/// Implementations (`WasapiAudioBackend`, `MockAudioBackend`) must publish mixer snapshots
/// to the real-time audio thread lock-free and emit `MeterSnapshot` updates only while active.
pub trait AudioBackend: Send + Sync {
    /// Human-readable adapter identifier (e.g., `"wasapi"`, `"mock"`).
    fn backend_name(&self) -> &'static str;

    /// Enumerates available audio input/output devices, flagging default & Elgato virtual endpoints.
    fn list_devices(&self) -> Result<Vec<AudioDeviceInfo>>;

    /// Lists running processes that can feed per-app loopback channels (active sessions first).
    fn list_audio_apps(&self) -> Result<Vec<AudioAppInfo>> {
        Ok(Vec::new())
    }

    /// Lists live per-application audio sessions grouped by playback endpoint.
    fn list_endpoint_app_sessions(&self) -> Result<Vec<EndpointAppSession>> {
        Ok(Vec::new())
    }

    /// Sets session volume (`0.0..=1.0`) for an application on a playback endpoint.
    fn set_app_session_volume(
        &self,
        _endpoint_id: &str,
        _process_name: &str,
        _pid: Option<u32>,
        _volume: f32,
    ) -> Result<()> {
        Ok(())
    }

    /// Sets session mute state for an application on a playback endpoint.
    fn set_app_session_mute(
        &self,
        _endpoint_id: &str,
        _process_name: &str,
        _pid: Option<u32>,
        _muted: bool,
    ) -> Result<()> {
        Ok(())
    }

    /// Starts the real-time audio engine with the supplied stream config and initial mixer state.
    fn start(&self, config: &AudioEngineConfig, initial_state: &MixerState) -> Result<()>;

    /// Stops the active audio streams cleanly.
    fn stop(&self) -> Result<()>;

    /// Reconfigures sample rate, buffer size, or exclusive mode cleanly.
    fn reconfigure(&self, config: &AudioEngineConfig, state: &MixerState) -> Result<()>;

    /// Atomically / lock-free publishes an updated mixer state snapshot to the audio callback.
    fn apply_mixer_state(&self, state: &MixerState) -> Result<()>;

    /// Returns the most recent metering snapshot without blocking the caller.
    fn meter_snapshot(&self) -> MeterSnapshot;

    /// Subscribes to event-driven metering updates (notifies only when audio is active).
    fn subscribe_meters(&self) -> watch::Receiver<MeterSnapshot>;

    /// Reports current backend health and xrun telemetry.
    fn status(&self) -> AudioEngineStatus;

    /// Starts the WAV tape recorder on `source_bus` (Monitor = A1, Stream = B1).
    fn start_recording(&self, source_bus: OutputBus) -> Result<RecorderStatus> {
        self.start_recording_source(source_bus.into(), WavBitDepth::Pcm16)
    }

    /// Starts the WAV tape recorder on any mix target (`Monitor`, `Stream`, `Both`, or `Custom`)
    /// with the chosen WAV bit depth (`16-bit PCM`, `24-bit PCM`, or `32-bit Float`).
    fn start_recording_source(
        &self,
        _source: RecordingSource,
        _bit_depth: WavBitDepth,
    ) -> Result<RecorderStatus> {
        Err(AudioristError::AudioBackend(format!(
            "recording is not supported by the `{}` backend",
            self.backend_name()
        )))
    }

    /// Stops the recorder and finalizes the WAV file (idempotent).
    fn stop_recording(&self) -> Result<RecorderStatus> {
        Ok(self.recorder_status())
    }

    /// Current recorder status (never blocks the audio thread).
    fn recorder_status(&self) -> RecorderStatus {
        RecorderStatus::default()
    }

    /// Plays a soundboard pad on its configured Monitor/Stream buses.
    fn trigger_sound_pad(&self, _pad: &SoundPad) -> Result<()> {
        Err(self.unsupported("soundboard"))
    }

    /// Monitor-only preview of a WAV file (recorder playback).
    fn play_wav_file(&self, _path: &Path) -> Result<()> {
        Err(self.unsupported("soundboard"))
    }

    /// Silences every soundboard voice.
    fn stop_soundboard(&self) {}

    /// Opens the native editor window of a live channel plugin slot.
    fn open_plugin_editor(&self, _channel_id: ChannelId, _slot_id: Uuid) -> Result<()> {
        Err(self.unsupported("plugin hosting"))
    }

    /// Attempts Wave Link-style per-app virtual playback endpoint isolation.
    /// Returns `Ok(Some((device_id, device_name)))` when routed to a free virtual sink,
    /// or `Ok(None)` to fall back seamlessly to `PROCESS_LOOPBACK`.
    fn isolate_app_to_virtual_endpoint(
        &self,
        _pid: u32,
        _app_name: &str,
        _channel_kind: ChannelKind,
        _used_device_ids: &[String],
    ) -> Result<Option<(String, String)>> {
        Ok(None)
    }

    /// Like [`Self::isolate_app_to_virtual_endpoint`], distinguishing `blocked_device_ids`
    /// (output mixes, Windows default, loopback channels — never shareable) from
    /// `app_used_device_ids` (other isolated app quarantine sinks — shareable when all dedicated
    /// virtual sinks are full because app capture uses strict per-process `PROCESS_LOOPBACK`).
    fn isolate_app_to_virtual_endpoint_with_fallback(
        &self,
        pid: u32,
        app_name: &str,
        channel_kind: ChannelKind,
        blocked_device_ids: &[String],
        app_used_device_ids: &[String],
    ) -> Result<Option<(String, String)>> {
        let mut combined = Vec::with_capacity(blocked_device_ids.len() + app_used_device_ids.len());
        combined.extend_from_slice(blocked_device_ids);
        combined.extend_from_slice(app_used_device_ids);
        self.isolate_app_to_virtual_endpoint(pid, app_name, channel_kind, &combined)
    }

    /// Resets a previously isolated process back to the OS default playback endpoint.
    fn reset_app_output_endpoint(&self, _pid: u32) -> Result<()> {
        Ok(())
    }

    /// Switches the OS default playback endpoint (all roles) to `device_id`.
    /// Only ever called from an explicit user action, never automatically.
    fn set_default_playback_endpoint(&self, _device_id: &str) -> Result<()> {
        Err(AudioristError::AudioBackend(
            "switching Windows default playback device is not supported by this backend".to_owned(),
        ))
    }

    /// Hints the audio backend to throttle or suspend heavy telemetry (FFT / meter snapshots)
    /// when Low-Resource Eco Mode is active or the desktop UI is hidden/minimized.
    fn set_telemetry_power_mode(&self, _eco_mode: bool, _ui_hidden: bool) {}

    #[doc(hidden)]
    fn unsupported(&self, what: &str) -> AudioristError {
        AudioristError::AudioBackend(format!(
            "{what} is not supported by the `{}` backend",
            self.backend_name()
        ))
    }
}

/// Domain-owned persistence contract for named mixer profiles.
///
/// Implemented by `InMemoryProfileRepository` and `JsonFileProfileRepository`.
pub trait ProfileRepository: Send + Sync {
    fn list_profiles(&self) -> Result<Vec<ProfileSummary>>;
    fn get_profile(&self, name: &str) -> Result<Option<Profile>>;
    fn save_profile(&self, profile: Profile) -> Result<()>;
    fn delete_profile(&self, name: &str) -> Result<bool>;
}
