//! Persistent mixer state: `%LOCALAPPDATA%\AudLink\state.json` (atomic writes)
//! plus an event-driven, debounced autosave thread that never polls.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;
use tracing::warn;

use crate::domain::models::{AudioSource, MixerEvent, MixerState, SoundPad};
use crate::domain::ports::{AudioBackend, ProfileRepository};
use crate::domain::service::MixerService;
use crate::domain::validation::validate_mixer_snapshot;
use crate::error::{AudLinkError, Result};
use crate::system::settings::{app_data_dir, write_json_atomic};

/// Quiet period after a mutation before the coalesced state is written.
const AUTOSAVE_DEBOUNCE: Duration = Duration::from_millis(400);

/// Serializes writers so the autosave thread and the shutdown flush never race
/// on the shared `state.json.tmp`.
static SAVE_LOCK: Mutex<()> = Mutex::new(());

/// Everything restored on launch. Sound pads live outside `MixerState`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PersistedState {
    pub mixer: MixerState,
    #[serde(default = "SoundPad::builtin_pads")]
    pub sound_pads: Vec<SoundPad>,
}

impl PersistedState {
    pub fn capture(service: &MixerService) -> Self {
        Self {
            mixer: service.state_snapshot(),
            sound_pads: service.sound_pads(),
        }
    }
}

/// `AUDLINK_STATE_PATH` when set, else `<app_data_dir>/state.json`.
pub fn default_state_path() -> PathBuf {
    match std::env::var_os("AUDLINK_STATE_PATH").filter(|v| !v.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => app_data_dir().join("state.json"),
    }
}

/// `<app_data_dir>/profiles` (`AUDLINK_PROFILES_DIR` is honored by `AppConfig`).
pub fn default_profiles_dir() -> PathBuf {
    app_data_dir().join("profiles")
}

/// Missing file -> `Ok(None)`. A corrupt or invalid file is logged and also
/// yields `Ok(None)` so startup falls back to defaults instead of failing.
/// Stale process ids are cleared: PIDs never survive a restart.
pub fn load_mixer_state(path: &Path) -> Result<Option<PersistedState>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(AudLinkError::Storage(format!(
                "cannot read mixer state {}: {e}",
                path.display()
            )))
        }
    };
    let mut saved: PersistedState = match serde_json::from_slice(&bytes) {
        Ok(saved) => saved,
        Err(err) => {
            warn!("ignoring corrupt mixer state {}: {err}", path.display());
            return Ok(None);
        }
    };
    for ch in &mut saved.mixer.channels {
        if let AudioSource::Application { pid, .. } = &mut ch.source {
            *pid = None;
        }
    }
    if let Err(err) = validate_mixer_snapshot(&saved.mixer.to_snapshot()) {
        warn!("ignoring invalid mixer state {}: {err}", path.display());
        return Ok(None);
    }
    Ok(Some(saved))
}

/// Boots the service from a restored state. A plugin whose binary is gone
/// fails `apply_mixer_state`, so on error retry once without plugin slots.
pub fn restore_service(
    mut state: MixerState,
    audio: Arc<dyn AudioBackend>,
    profiles: Arc<dyn ProfileRepository>,
) -> Result<MixerService> {
    match MixerService::new(state.clone(), audio.clone(), profiles.clone()) {
        Ok(service) => Ok(service),
        Err(err) => {
            warn!("saved mixer state failed to apply ({err}); retrying without plugin slots");
            for ch in &mut state.channels {
                ch.plugins.clear();
            }
            MixerService::new(state, audio, profiles)
        }
    }
}

/// Atomically writes `state` (temp file + rename).
pub fn save_mixer_state(path: &Path, state: &PersistedState) -> Result<()> {
    let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    write_json_atomic(path, state)
}

/// Best-effort synchronous save of the live service state.
pub fn flush_mixer_state(service: &MixerService, path: &Path) {
    if let Err(err) = save_mixer_state(path, &PersistedState::capture(service)) {
        warn!("could not save mixer state: {err}");
    }
}

/// Spawns a thread that blocks on the event bus (zero polling). The first
/// mutating event starts a short debounce; every event that arrives in that
/// window is coalesced into one atomic save.
pub fn spawn_autosave(service: Arc<MixerService>, path: PathBuf) -> std::io::Result<()> {
    let mut rx = service.subscribe_events();
    std::thread::Builder::new()
        .name("audlink-autosave".to_owned())
        .spawn(move || loop {
            match rx.blocking_recv() {
                Ok(MixerEvent::DevicesChanged { .. }) => {}
                Ok(_) | Err(RecvError::Lagged(_)) => {
                    std::thread::sleep(AUTOSAVE_DEBOUNCE);
                    // Drop everything queued during the debounce: one save covers it.
                    rx = rx.resubscribe();
                    flush_mixer_state(&service, &path);
                }
                Err(RecvError::Closed) => break,
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::MockAudioBackend;
    use crate::domain::models::{
        CustomMixState, MixKind, PluginFormat, PluginSlotState, SpatialMode,
    };
    use crate::storage::InMemoryProfileRepository;

    #[test]
    fn missing_and_corrupt_files_fall_back_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        assert_eq!(load_mixer_state(&path).unwrap(), None);

        fs::write(&path, b"{ not json").unwrap();
        assert_eq!(load_mixer_state(&path).unwrap(), None);

        // Parses but fails validation (gain far out of range).
        let mut bad = MixerState::default_studio();
        bad.channels[0].monitor_gain_db = 9_999.0;
        let bad = PersistedState {
            mixer: bad,
            sound_pads: Vec::new(),
        };
        fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        assert_eq!(load_mixer_state(&path).unwrap(), None);
    }

    fn plugin_slot(path: &str) -> PluginSlotState {
        PluginSlotState {
            slot_id: uuid::Uuid::new_v4(),
            plugin_id: "vst3:comp".into(),
            name: "Comp".into(),
            format: PluginFormat::Vst3,
            path: path.into(),
            enabled: true,
            parameters: Vec::new(),
        }
    }

    #[test]
    fn full_state_roundtrips_and_clears_stale_pids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("state.json");

        let mut mixer = MixerState::default_studio();
        let ch = &mut mixer.channels[1];
        ch.monitor_gain_db = -7.5;
        ch.stream_gain_db = -3.0;
        ch.monitor_muted = true;
        ch.stream_muted = true;
        ch.dsp_chain.eq.enabled = true;
        ch.dsp_chain.eq.bands[2].gain_db = 4.5;
        ch.dsp_chain.noise_suppression.enabled = true;
        ch.dsp_chain.spatial.mode = SpatialMode::Spatial3D;
        ch.dsp_chain.spatial.azimuth_deg = 30.0;
        ch.intellipan.enabled = true;
        ch.plugins.push(plugin_slot("C:/Plugins/Comp.vst3"));
        ch.source = AudioSource::Application {
            process_name: "game.exe".into(),
            pid: Some(4242),
            isolated_device_id: None,
            isolated_device_name: None,
        };
        mixer.master.a2.output_device_id = Some("speakers-2".into());
        mixer.custom_mixes.push(CustomMixState {
            id: uuid::Uuid::new_v4(),
            name: "Discord".into(),
            kind: MixKind::Virtual,
            output_device_id: Some("cable-in".into()),
            gain_db: -2.0,
            muted: false,
            color_accent: "#22C55E".into(),
        });

        let mut pads = SoundPad::builtin_pads();
        pads[0].volume_db = -12.0;
        pads[0].hotkey = Some("F13".into());

        let saved = PersistedState {
            mixer: mixer.clone(),
            sound_pads: pads.clone(),
        };
        save_mixer_state(&path, &saved).unwrap();
        assert!(!path.with_extension("json.tmp").exists());

        let loaded = load_mixer_state(&path).unwrap().expect("state restored");
        let mut expected = mixer;
        expected.channels[1].source = AudioSource::Application {
            process_name: "game.exe".into(),
            pid: None,
            isolated_device_id: None,
            isolated_device_name: None,
        };
        assert_eq!(loaded.mixer, expected);
        assert_eq!(loaded.sound_pads, pads);
    }

    #[test]
    fn restore_drops_missing_plugins_instead_of_failing() {
        let mut mixer = MixerState::default_studio();
        mixer.channels[0].monitor_gain_db = -9.0;
        mixer.channels[0]
            .plugins
            .push(plugin_slot("Z:/definitely/missing/Gone.vst3"));
        mixer.master.a2.output_device_id = Some("speakers-2".into());

        let service = restore_service(
            mixer,
            Arc::new(MockAudioBackend::new()),
            Arc::new(InMemoryProfileRepository::new()),
        )
        .expect("restore falls back instead of failing");
        let live = service.state_snapshot();
        assert!(live.channels[0].plugins.is_empty());
        assert_eq!(live.channels[0].monitor_gain_db, -9.0);
        assert_eq!(
            live.master.a2.output_device_id.as_deref(),
            Some("speakers-2")
        );
    }

    #[test]
    fn legacy_file_without_sound_pads_gets_builtins() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let json = serde_json::json!({ "mixer": MixerState::default_studio() });
        fs::write(&path, json.to_string()).unwrap();
        let loaded = load_mixer_state(&path).unwrap().unwrap();
        assert_eq!(loaded.sound_pads, SoundPad::builtin_pads());
    }
}
