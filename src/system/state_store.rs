//! Persistent mixer state: `%LOCALAPPDATA%\Audiorist\state.json` (atomic writes)
//! plus an event-driven, debounced autosave thread that never polls.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;
use tracing::warn;
use uuid::Uuid;

use crate::domain::models::{
    AudioSource, ChannelId, MixerEvent, MixerSnapshot, MixerState, SoundPad,
};
use crate::domain::ports::{AudioBackend, ProfileRepository};
use crate::domain::service::MixerService;
use crate::domain::validation::validate_mixer_snapshot;
use crate::error::{AudioristError, Result};
use crate::system::settings::{app_data_dir, write_json_atomic};

/// Quiet period after a mutation before the coalesced state is written.
const AUTOSAVE_DEBOUNCE: Duration = Duration::from_millis(400);

/// Warning surfaced in the UI when Safe Mode bypasses saved VST plugins after a prior crash.
pub const SAFE_MODE_WARNING: &str =
    "Safe Mode: bypassed saved VST plugins after a previous crash. Re-enable them in Effects & Plugins.";

/// Sidecar crash sentinel written while restoring persisted plugin slots on startup.
pub fn plugin_sentinel_path(state_path: &Path) -> PathBuf {
    match state_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => dir.join(".plugin_restore_in_progress"),
        None => PathBuf::from(".plugin_restore_in_progress"),
    }
}

/// True when a previous launch left the plugin-restore sentinel behind (crash or hang).
pub fn was_plugin_crash_detected(path: &Path) -> bool {
    path.exists()
}

/// Marks the start of loading a persisted plugin slot so a crash/hang triggers Safe Mode next boot.
pub fn mark_plugin_restore_begin(path: &Path, label: &str) {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = fs::create_dir_all(parent);
    }
    if let Err(err) = fs::write(path, label.as_bytes()) {
        warn!(
            "could not write plugin restore sentinel {}: {err}",
            path.display()
        );
    }
}

/// Clears the plugin-restore sentinel after loading finishes cleanly (or on Safe Mode entry).
pub fn mark_plugin_restore_done(path: &Path) {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => warn!(
            "could not clear plugin restore sentinel {}: {err}",
            path.display()
        ),
    }
}

/// Startup plugin plan produced before `MixerService::new` so GPUI opens immediately.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct StartupPluginPlan {
    pub safe_mode_warning: Option<String>,
    pub deferred_plugins: Vec<(ChannelId, Uuid, String)>,
}

/// Checks the crash sentinel and prepares `state` so startup never loads VST DLLs on the main thread.
///
/// - If a prior launch crashed during plugin restore: clears the sentinel, disables every saved
///   plugin slot (keeping their config visible in the UI), and returns [`SAFE_MODE_WARNING`].
/// - Otherwise: temporarily marks enabled slots disabled and returns them in `deferred_plugins`
///   for resilient, sentinel-guarded background loading after the window opens.
pub fn prepare_plugin_startup(state: &mut MixerState, state_path: &Path) -> StartupPluginPlan {
    let sentinel = plugin_sentinel_path(state_path);
    if was_plugin_crash_detected(&sentinel) {
        mark_plugin_restore_done(&sentinel);
        let mut bypassed = 0usize;
        for ch in &mut state.channels {
            for slot in &mut ch.plugins {
                if slot.enabled {
                    slot.enabled = false;
                    bypassed += 1;
                }
            }
        }
        warn!(
            bypassed,
            sentinel = %sentinel.display(),
            "previous plugin restore crashed or hung; activating Safe Mode"
        );
        return StartupPluginPlan {
            safe_mode_warning: Some(SAFE_MODE_WARNING.to_owned()),
            deferred_plugins: Vec::new(),
        };
    }

    let mut deferred_plugins = Vec::new();
    for ch in &mut state.channels {
        for slot in &mut ch.plugins {
            if slot.enabled {
                slot.enabled = false;
                deferred_plugins.push((ch.id, slot.slot_id, slot.name.clone()));
            }
        }
    }
    StartupPluginPlan {
        safe_mode_warning: None,
        deferred_plugins,
    }
}

/// Re-enables deferred plugin slots one by one behind the crash sentinel.
/// One failing plugin logs a warning and stays bypassed instead of aborting the rest.
pub fn restore_deferred_plugins(
    service: &MixerService,
    slots: &[(ChannelId, Uuid, String)],
    sentinel_path: &Path,
) -> Vec<(ChannelId, Uuid, String)> {
    let mut failed = Vec::new();
    for (channel_id, slot_id, name) in slots {
        mark_plugin_restore_begin(sentinel_path, &format!("{name} ({slot_id})"));
        let res = service.update_channel_plugin(*channel_id, *slot_id, Some(true), &[]);
        mark_plugin_restore_done(sentinel_path);
        if let Err(err) = res {
            warn!(
                channel_id = %channel_id,
                slot_id = %slot_id,
                plugin = %name,
                "deferred plugin restore failed; keeping slot bypassed: {err}"
            );
            failed.push((*channel_id, *slot_id, err.to_string()));
        }
    }
    failed
}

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

/// `AUDIORIST_STATE_PATH` when set, else `<app_data_dir>/state.json`.
pub fn default_state_path() -> PathBuf {
    match std::env::var_os("AUDIORIST_STATE_PATH").filter(|v| !v.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => app_data_dir().join("state.json"),
    }
}

/// `<app_data_dir>/profiles` (`AUDIORIST_PROFILES_DIR` is honored by `AppConfig`).
pub fn default_profiles_dir() -> PathBuf {
    app_data_dir().join("profiles")
}

/// Independent workspace slots stored beside `state.json` so Wave Link and Voicemeeter
/// layouts can be swapped without overwriting each other's channels, mixes, or routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MixerWorkspace {
    WaveLink,
    Voicemeeter,
}

impl MixerWorkspace {
    const fn filename(self) -> &'static str {
        match self {
            Self::WaveLink => "workspace_wavelink.json",
            Self::Voicemeeter => "workspace_voicemeeter.json",
        }
    }
}

/// Path to the persisted snapshot slot for `workspace` alongside `state_path`.
pub fn workspace_state_path(state_path: &Path, workspace: MixerWorkspace) -> PathBuf {
    match state_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => dir.join(workspace.filename()),
        None => PathBuf::from(workspace.filename()),
    }
}

/// Validates and atomically writes `snapshot` to `workspace`'s sidecar slot beside `state_path`.
pub fn save_workspace_snapshot(
    state_path: &Path,
    workspace: MixerWorkspace,
    snapshot: &MixerSnapshot,
) -> Result<()> {
    validate_mixer_snapshot(snapshot)?;
    let path = workspace_state_path(state_path, workspace);
    let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    write_json_atomic(&path, snapshot)
}

/// Loads and validates `workspace`'s sidecar snapshot beside `state_path`, or `Ok(None)` if absent.
pub fn load_workspace_snapshot(
    state_path: &Path,
    workspace: MixerWorkspace,
) -> Result<Option<MixerSnapshot>> {
    let path = workspace_state_path(state_path, workspace);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(AudioristError::Storage(format!(
                "cannot read workspace snapshot {}: {e}",
                path.display()
            )))
        }
    };
    let snapshot: MixerSnapshot = serde_json::from_slice(&bytes).map_err(|err| {
        AudioristError::Storage(format!(
            "corrupt workspace snapshot {}: {err}",
            path.display()
        ))
    })?;
    validate_mixer_snapshot(&snapshot)?;
    Ok(Some(snapshot))
}

/// Missing file -> `Ok(None)`. A corrupt or invalid file is logged and also
/// yields `Ok(None)` so startup falls back to defaults instead of failing.
/// Stale process ids are cleared: PIDs never survive a restart.
pub fn load_mixer_state(path: &Path) -> Result<Option<PersistedState>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(AudioristError::Storage(format!(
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

/// Best-effort synchronous save of the live service state (`state.json`) and its matching
/// active workspace sidecar (`workspace_wavelink.json` or `workspace_voicemeeter.json`).
pub fn flush_mixer_state(service: &MixerService, path: &Path) {
    let captured = PersistedState::capture(service);
    if let Err(err) = save_mixer_state(path, &captured) {
        warn!("could not save mixer state: {err}");
    }
    let workspace = if captured.mixer.master.voicemeeter_mode {
        MixerWorkspace::Voicemeeter
    } else {
        MixerWorkspace::WaveLink
    };
    if let Err(err) = save_workspace_snapshot(path, workspace, &captured.mixer.to_snapshot()) {
        warn!("could not save active workspace snapshot: {err}");
    }
}

/// Spawns a thread that blocks on the event bus (zero polling). The first
/// mutating event starts a short debounce; every event that arrives in that
/// window is coalesced into one atomic save.
pub fn spawn_autosave(service: Arc<MixerService>, path: PathBuf) -> std::io::Result<()> {
    let mut rx = service.subscribe_events();
    std::thread::Builder::new()
        .name("audiorist-autosave".to_owned())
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

    #[test]
    fn crash_sentinel_triggers_safe_mode_and_bypasses_plugins_preserving_slots() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.json");
        let sentinel = plugin_sentinel_path(&state_path);
        assert_eq!(sentinel, dir.path().join(".plugin_restore_in_progress"));
        assert!(!was_plugin_crash_detected(&sentinel));

        mark_plugin_restore_begin(&sentinel, "CrashyVST");
        assert!(was_plugin_crash_detected(&sentinel));

        let mut mixer = MixerState::default_studio();
        let slot = plugin_slot("Z:/definitely/missing/Crashy.vst3");
        let slot_id = slot.slot_id;
        mixer.channels[0].plugins.push(slot);

        let plan = prepare_plugin_startup(&mut mixer, &state_path);
        assert!(!was_plugin_crash_detected(&sentinel));
        assert_eq!(plan.safe_mode_warning.as_deref(), Some(SAFE_MODE_WARNING));
        assert!(plan.deferred_plugins.is_empty());
        assert_eq!(mixer.channels[0].plugins.len(), 1);
        assert_eq!(mixer.channels[0].plugins[0].slot_id, slot_id);
        assert!(!mixer.channels[0].plugins[0].enabled);

        // Restoring with bypassed slots succeeds without loading the missing DLL.
        let service = restore_service(
            mixer,
            Arc::new(MockAudioBackend::new()),
            Arc::new(InMemoryProfileRepository::new()),
        )
        .expect("Safe Mode boot must succeed without touching plugin DLLs");
        let live = service.state_snapshot();
        assert_eq!(live.channels[0].plugins.len(), 1);
        assert!(!live.channels[0].plugins[0].enabled);
    }

    #[test]
    fn normal_startup_defers_enabled_plugins_and_clears_sentinel_after_restore() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.json");
        let sentinel = plugin_sentinel_path(&state_path);

        let mut mixer = MixerState::default_studio();
        let ch_id = mixer.channels[0].id;
        let slot = plugin_slot("Z:/definitely/missing/Deferred.vst3");
        let slot_id = slot.slot_id;
        mixer.channels[0].plugins.push(slot);

        let plan = prepare_plugin_startup(&mut mixer, &state_path);
        assert_eq!(plan.safe_mode_warning, None);
        assert_eq!(plan.deferred_plugins.len(), 1);
        assert_eq!(plan.deferred_plugins[0].0, ch_id);
        assert_eq!(plan.deferred_plugins[0].1, slot_id);
        assert!(!mixer.channels[0].plugins[0].enabled);

        let service = restore_service(
            mixer,
            Arc::new(MockAudioBackend::new()),
            Arc::new(InMemoryProfileRepository::new()),
        )
        .expect("initial boot skips plugin DLLs");

        let failures = restore_deferred_plugins(&service, &plan.deferred_plugins, &sentinel);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].1, slot_id);
        assert!(
            !was_plugin_crash_detected(&sentinel),
            "sentinel must be cleared after normal deferred restore"
        );
        // Failed slot stays visible in UI but safely bypassed.
        let live = service.state_snapshot();
        assert_eq!(live.channels[0].plugins.len(), 1);
        assert!(!live.channels[0].plugins[0].enabled);
    }

    #[test]
    fn workspace_snapshots_save_and_load_independently() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("nested").join("state.json");

        assert_eq!(
            workspace_state_path(&state_path, MixerWorkspace::WaveLink),
            dir.path().join("nested").join("workspace_wavelink.json")
        );
        assert_eq!(
            workspace_state_path(&state_path, MixerWorkspace::Voicemeeter),
            dir.path().join("nested").join("workspace_voicemeeter.json")
        );
        assert_eq!(
            workspace_state_path(Path::new("state.json"), MixerWorkspace::WaveLink),
            PathBuf::from("workspace_wavelink.json")
        );

        assert_eq!(
            load_workspace_snapshot(&state_path, MixerWorkspace::WaveLink).unwrap(),
            None
        );
        assert_eq!(
            load_workspace_snapshot(&state_path, MixerWorkspace::Voicemeeter).unwrap(),
            None
        );

        let mut wl = MixerState::default_studio();
        wl.channels[0].monitor_gain_db = -4.5;
        let wl_snap = wl.to_snapshot();

        let vm_snap = MixerState::voicemeeter_potato_preset(&[]).to_snapshot();

        save_workspace_snapshot(&state_path, MixerWorkspace::WaveLink, &wl_snap).unwrap();
        save_workspace_snapshot(&state_path, MixerWorkspace::Voicemeeter, &vm_snap).unwrap();
        assert!(!dir
            .path()
            .join("nested")
            .join("workspace_wavelink.json.tmp")
            .exists());
        assert!(!dir
            .path()
            .join("nested")
            .join("workspace_voicemeeter.json.tmp")
            .exists());

        let loaded_wl = load_workspace_snapshot(&state_path, MixerWorkspace::WaveLink)
            .unwrap()
            .expect("Wave Link workspace loaded");
        let loaded_vm = load_workspace_snapshot(&state_path, MixerWorkspace::Voicemeeter)
            .unwrap()
            .expect("Voicemeeter workspace loaded");
        assert_eq!(loaded_wl, wl_snap);
        assert_eq!(loaded_vm, vm_snap);
        assert!(!loaded_wl.master.voicemeeter_mode);
        assert!(loaded_vm.master.voicemeeter_mode);

        // Invalid snapshots are rejected on save and corrupt JSON fails cleanly on load.
        let mut bad = wl_snap;
        bad.channels[0].monitor_gain_db = 999.0;
        assert!(save_workspace_snapshot(&state_path, MixerWorkspace::WaveLink, &bad).is_err());

        fs::write(
            workspace_state_path(&state_path, MixerWorkspace::Voicemeeter),
            b"{not json",
        )
        .unwrap();
        assert!(load_workspace_snapshot(&state_path, MixerWorkspace::Voicemeeter).is_err());
    }
}
