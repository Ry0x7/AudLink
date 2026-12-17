//! Portable full-app backup Export/Import (`settings.json`, mixer state, Wave Link / Potato
//! workspaces, soundboard pads, and saved profiles) plus automatic and manual migration from
//! legacy **AudLink** and **Audiorist** app data directories.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::warn;

use crate::domain::models::{
    AudioEngineConfig, AudioSource, BananaBus, BusPatch, ChannelState, MixerSnapshot, Profile,
    MAX_IDENT_LEN,
};
use crate::domain::ports::ProfileRepository;
use crate::domain::service::MixerService;
use crate::domain::validation::{
    validate_engine_config, validate_ident, validate_mixer_snapshot, validate_profile_name,
    validate_sound_pad,
};
use crate::error::{AudTatoError, Result};
use crate::storage::JsonFileProfileRepository;
use crate::system::settings::{
    app_data_dir, default_settings_path, load_settings, save_settings, write_json_atomic,
    UserSettings,
};
use crate::system::startup::set_startup_enabled;
use crate::system::state_store::{
    default_profiles_dir, default_state_path, load_mixer_state, load_workspace_snapshot,
    save_mixer_state, save_workspace_snapshot, workspace_state_path, MixerWorkspace,
    PersistedState,
};
use crate::ui::model::UiPrefs;

/// Current backup JSON schema version.
pub const BACKUP_SCHEMA_VERSION: u32 = 1;
/// Hard ceiling for backup / standalone JSON files (8 MiB).
pub const MAX_BACKUP_BYTES: usize = 8 * 1024 * 1024;
/// Maximum profiles permitted inside one backup bundle.
pub const MAX_BACKUP_PROFILES: usize = 128;
/// Maximum soundboard pads permitted inside one backup bundle.
pub const MAX_BACKUP_SOUND_PADS: usize = 64;
/// Maximum hotkey entries permitted in imported settings.
pub const MAX_BACKUP_KEYBINDS: usize = 64;
/// Maximum custom VST scan directories permitted in imported settings.
pub const MAX_BACKUP_VST_PATHS: usize = 64;
/// Non-destructive snapshot profile created once before overwriting live mixer state.
pub const BACKUP_SAFETY_PROFILE: &str = "Before Backup Import";

const MAX_KEYBIND_LABEL_LEN: usize = 64;
const MAX_PATH_SETTING_LEN: usize = 512;
const MAX_UI_PREFS_BYTES: u64 = 64 * 1024;

/// Every field name recognized on [`UserSettings`]; prevents `{}` or arbitrary JSON
/// from silently deserializing as valid standalone settings.
const KNOWN_SETTINGS_KEYS: &[&str] = &[
    "launch_at_startup",
    "minimize_to_tray",
    "close_to_tray",
    "start_minimized",
    "dark_theme",
    "theme_id",
    "accent_color",
    "keybinds",
    "pro_mode",
    "mini_mode",
    "horizontal_mixer",
    "mixer_layout",
    "console_horizontal",
    "audiophile_mode",
    "secondary_speakers_device_id",
    "dual_output_mode",
    "onboarding_completed",
    "recordings_dir",
    "vst_scan_paths",
    "sample_rate",
    "buffer_frames",
    "exclusive_mode",
    "safe_buffer_mode",
    "auto_update",
    "voicemeeter_mode",
    "auto_separate_apps_on_launch",
    "low_resource_mode",
    "wavelink_pro_mode",
    "voicemeeter_pro_mode",
    "potato_apps_display",
    "potato_studio_dock",
    "potato_spectrum_style",
    "potato_spectrum_source",
    "support_prompt",
];

const LEGACY_APPS: [(&str, &str, &str); 2] = [
    ("AudLink", "AudLink", ".audlink-data"),
    ("Audiorist", "Audiorist", ".audiorist-data"),
];

fn default_app_name() -> String {
    "AudTato".to_owned()
}

/// Full portable AudTato backup bundle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppBackup {
    pub schema_version: u32,
    #[serde(default = "default_app_name")]
    pub app: String,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub exported_at_ms: u64,
    #[serde(default)]
    pub settings: Option<UserSettings>,
    #[serde(default)]
    pub state: Option<PersistedState>,
    #[serde(default)]
    pub workspace_wavelink: Option<MixerSnapshot>,
    #[serde(default)]
    pub workspace_voicemeeter: Option<MixerSnapshot>,
    #[serde(default)]
    pub profiles: Vec<Profile>,
}

/// Source format identified when parsing or loading an import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportSourceKind {
    FullBackup,
    StandaloneSettings,
    StandaloneState,
    LegacyDirectory,
}

/// Summary returned to UI and API callers after importing a backup or legacy folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupImportSummary {
    pub source_app: String,
    pub source_kind: ImportSourceKind,
    pub imported_settings: bool,
    pub imported_mixer_state: bool,
    pub channels_imported: usize,
    pub sound_pads_imported: usize,
    pub workspaces_imported: usize,
    pub profiles_imported: usize,
    pub bypassed_plugins: usize,
    pub warnings: Vec<String>,
}

/// Discovered legacy `AudLink` or `Audiorist` local data directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LegacyAppInstallation {
    pub app_name: String,
    pub data_dir: PathBuf,
    pub has_settings: bool,
    pub has_state: bool,
    pub has_workspaces: bool,
    pub profile_count: usize,
    pub latest_modified_secs: u64,
}

/// Target local storage paths for AudTato persistence and auto-migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupPaths {
    pub app_dir: PathBuf,
    pub settings_path: PathBuf,
    pub state_path: PathBuf,
    pub profiles_dir: PathBuf,
}

impl BackupPaths {
    /// Resolves the live `%LOCALAPPDATA%\AudTato` (or env-overridden) paths.
    pub fn default_app_paths() -> Self {
        Self {
            app_dir: app_data_dir(),
            settings_path: default_settings_path(),
            state_path: default_state_path(),
            profiles_dir: default_profiles_dir(),
        }
    }

    /// Builds a self-contained path set rooted inside `dir` (useful for tests).
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            app_dir: dir.to_path_buf(),
            settings_path: dir.join("settings.json"),
            state_path: dir.join("state.json"),
            profiles_dir: dir.join("profiles"),
        }
    }
}

/// Result of automatic first-launch legacy data migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoMigrationReport {
    pub source_app: String,
    pub source_dir: PathBuf,
    pub summary: BackupImportSummary,
}

fn unix_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn strip_stale_pids(channels: &mut [ChannelState]) {
    for ch in channels {
        if let AudioSource::Application { pid, .. } = &mut ch.source {
            *pid = None;
        }
    }
}

fn validate_printable_bounded(field: &str, raw: &str, max_chars: usize) -> Result<()> {
    if raw.chars().count() > max_chars || raw.chars().any(char::is_control) {
        return Err(AudTatoError::validation(
            field,
            format!("must be at most {max_chars} printable characters"),
        ));
    }
    Ok(())
}

fn validate_user_settings(settings: &UserSettings) -> Result<()> {
    validate_engine_config(&AudioEngineConfig {
        sample_rate: settings.sample_rate,
        buffer_frames: settings.buffer_frames,
        exclusive_mode: settings.exclusive_mode,
        safe_buffer_mode: settings.safe_buffer_mode,
    })?;
    if settings.keybinds.len() > MAX_BACKUP_KEYBINDS {
        return Err(AudTatoError::LimitExceeded {
            resource: "backup keybinds",
            max: MAX_BACKUP_KEYBINDS,
        });
    }
    for kb in &settings.keybinds {
        validate_printable_bounded("settings.keybinds.label", &kb.label, MAX_KEYBIND_LABEL_LEN)?;
    }
    if settings.vst_scan_paths.len() > MAX_BACKUP_VST_PATHS {
        return Err(AudTatoError::LimitExceeded {
            resource: "backup vst scan paths",
            max: MAX_BACKUP_VST_PATHS,
        });
    }
    for path in &settings.vst_scan_paths {
        validate_printable_bounded("settings.vst_scan_paths", path, MAX_PATH_SETTING_LEN)?;
    }
    if let Some(dir) = &settings.recordings_dir {
        validate_printable_bounded("settings.recordings_dir", dir, MAX_PATH_SETTING_LEN)?;
    }
    if let Some(id) = settings
        .secondary_speakers_device_id
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        validate_ident("settings.secondary_speakers_device_id", id)?;
    }
    Ok(())
}

/// Captures an [`AppBackup`] from explicit settings, live service state/profiles, and optional workspaces.
pub fn build_app_backup_from_parts(
    settings: UserSettings,
    service: &MixerService,
    mut workspace_wavelink: Option<MixerSnapshot>,
    mut workspace_voicemeeter: Option<MixerSnapshot>,
) -> Result<AppBackup> {
    let mut state = PersistedState::capture(service);
    strip_stale_pids(&mut state.mixer.channels);
    if let Some(wl) = &mut workspace_wavelink {
        strip_stale_pids(&mut wl.channels);
    }
    if let Some(vm) = &mut workspace_voicemeeter {
        strip_stale_pids(&mut vm.channels);
    }
    let mut profiles = service.export_profiles()?;
    for profile in &mut profiles {
        strip_stale_pids(&mut profile.snapshot.channels);
    }

    let mut backup = AppBackup {
        schema_version: BACKUP_SCHEMA_VERSION,
        app: default_app_name(),
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        exported_at_ms: unix_timestamp_ms(),
        settings: Some(settings),
        state: Some(state),
        workspace_wavelink,
        workspace_voicemeeter,
        profiles,
    };
    validate_and_normalize_backup(&mut backup)?;
    Ok(backup)
}

/// Captures a full [`AppBackup`], reading Wave Link and Voicemeeter workspace sidecars beside `state_path`.
pub fn build_app_backup(
    settings: &UserSettings,
    service: &MixerService,
    state_path: &Path,
) -> Result<AppBackup> {
    let wl = load_workspace_snapshot(state_path, MixerWorkspace::WaveLink)
        .ok()
        .flatten();
    let vm = load_workspace_snapshot(state_path, MixerWorkspace::Voicemeeter)
        .ok()
        .flatten();
    build_app_backup_from_parts(settings.clone(), service, wl, vm)
}

/// Validates and atomically writes `backup` to `path`.
pub fn write_backup_file(path: &Path, backup: &AppBackup) -> Result<()> {
    let mut normalized = backup.clone();
    validate_and_normalize_backup(&mut normalized)?;
    write_json_atomic(path, &normalized)
}

/// Validates and normalizes an [`AppBackup`] in place, stripping stale PIDs and enforcing all limits.
pub fn validate_and_normalize_backup(backup: &mut AppBackup) -> Result<()> {
    if backup.schema_version != BACKUP_SCHEMA_VERSION {
        return Err(AudTatoError::validation(
            "schema_version",
            format!(
                "unsupported backup schema version {} (expected {BACKUP_SCHEMA_VERSION})",
                backup.schema_version
            ),
        ));
    }

    let app_trimmed = backup.app.trim();
    if app_trimmed.is_empty() {
        backup.app = default_app_name();
    } else {
        validate_printable_bounded("app", app_trimmed, MAX_IDENT_LEN)?;
        backup.app = app_trimmed.to_owned();
    }

    if backup.settings.is_none()
        && backup.state.is_none()
        && backup.workspace_wavelink.is_none()
        && backup.workspace_voicemeeter.is_none()
        && backup.profiles.is_empty()
    {
        return Err(AudTatoError::validation(
            "backup",
            "backup contains no settings, mixer state, workspaces, or profiles",
        ));
    }

    if let Some(settings) = &backup.settings {
        validate_user_settings(settings)?;
    }

    if let Some(state) = &mut backup.state {
        strip_stale_pids(&mut state.mixer.channels);
        validate_mixer_snapshot(&state.mixer.to_snapshot())?;
        if state.sound_pads.len() > MAX_BACKUP_SOUND_PADS {
            return Err(AudTatoError::LimitExceeded {
                resource: "backup soundboard pads",
                max: MAX_BACKUP_SOUND_PADS,
            });
        }
        for pad in &state.sound_pads {
            validate_sound_pad(pad)?;
        }
    }

    for workspace in [
        backup.workspace_wavelink.as_mut(),
        backup.workspace_voicemeeter.as_mut(),
    ]
    .into_iter()
    .flatten()
    {
        strip_stale_pids(&mut workspace.channels);
        validate_mixer_snapshot(workspace)?;
    }

    if backup.profiles.len() > MAX_BACKUP_PROFILES {
        return Err(AudTatoError::LimitExceeded {
            resource: "backup profiles",
            max: MAX_BACKUP_PROFILES,
        });
    }
    let mut seen_names: HashSet<String> = HashSet::with_capacity(backup.profiles.len());
    for profile in &mut backup.profiles {
        profile.name = validate_profile_name(&profile.name)?;
        let key = profile.name.to_ascii_lowercase();
        if !seen_names.insert(key) {
            return Err(AudTatoError::Conflict(format!(
                "duplicate profile `{}` in backup",
                profile.name
            )));
        }
        strip_stale_pids(&mut profile.snapshot.channels);
        validate_mixer_snapshot(&profile.snapshot)?;
    }

    Ok(())
}

/// Parses and validates an AudTato backup bundle, standalone `settings.json`, or standalone `state.json`.
pub fn parse_backup_json(bytes: &[u8]) -> Result<(AppBackup, ImportSourceKind)> {
    if bytes.is_empty() {
        return Err(AudTatoError::validation("backup", "backup JSON is empty"));
    }
    if bytes.len() > MAX_BACKUP_BYTES {
        return Err(AudTatoError::validation(
            "backup",
            format!("backup exceeds max size ({MAX_BACKUP_BYTES} bytes)"),
        ));
    }

    let value: Value = serde_json::from_slice(bytes)
        .map_err(|err| AudTatoError::validation("backup", format!("invalid JSON: {err}")))?;
    let map = value
        .as_object()
        .ok_or_else(|| AudTatoError::validation("backup", "backup JSON must be an object"))?;

    let (mut backup, kind) = if map.contains_key("schema_version") {
        let parsed: AppBackup = serde_json::from_value(value).map_err(|err| {
            AudTatoError::validation("backup", format!("invalid backup bundle: {err}"))
        })?;
        (parsed, ImportSourceKind::FullBackup)
    } else if map.get("mixer").is_some_and(Value::is_object) {
        let state: PersistedState = serde_json::from_value(value).map_err(|err| {
            AudTatoError::validation("backup", format!("invalid state.json: {err}"))
        })?;
        (
            AppBackup {
                schema_version: BACKUP_SCHEMA_VERSION,
                app: "Standalone state.json".to_owned(),
                app_version: String::new(),
                exported_at_ms: unix_timestamp_ms(),
                settings: None,
                state: Some(state),
                workspace_wavelink: None,
                workspace_voicemeeter: None,
                profiles: Vec::new(),
            },
            ImportSourceKind::StandaloneState,
        )
    } else if map
        .keys()
        .any(|k| KNOWN_SETTINGS_KEYS.contains(&k.as_str()))
    {
        let settings: UserSettings = serde_json::from_value(value).map_err(|err| {
            AudTatoError::validation("backup", format!("invalid settings.json: {err}"))
        })?;
        (
            AppBackup {
                schema_version: BACKUP_SCHEMA_VERSION,
                app: "Standalone settings.json".to_owned(),
                app_version: String::new(),
                exported_at_ms: unix_timestamp_ms(),
                settings: Some(settings),
                state: None,
                workspace_wavelink: None,
                workspace_voicemeeter: None,
                profiles: Vec::new(),
            },
            ImportSourceKind::StandaloneSettings,
        )
    } else {
        return Err(AudTatoError::validation(
            "backup",
            "JSON file is not an AudTato/AudLink backup, settings.json, or state.json",
        ));
    };

    validate_and_normalize_backup(&mut backup)?;
    Ok((backup, kind))
}

/// Reads and validates a backup, `settings.json`, or `state.json` from `path` (bounded to 8 MiB).
pub fn read_backup_file(path: &Path) -> Result<(AppBackup, ImportSourceKind)> {
    let meta = fs::metadata(path).map_err(|err| {
        AudTatoError::Storage(format!("cannot inspect {}: {err}", path.display()))
    })?;
    if !meta.is_file() {
        return Err(AudTatoError::validation(
            "backup",
            format!("{} is not a regular file", path.display()),
        ));
    }
    if meta.len() > MAX_BACKUP_BYTES as u64 {
        return Err(AudTatoError::validation(
            "backup",
            format!(
                "backup file {} exceeds max size ({MAX_BACKUP_BYTES} bytes)",
                path.display()
            ),
        ));
    }
    let bytes = fs::read(path)
        .map_err(|err| AudTatoError::Storage(format!("cannot read {}: {err}", path.display())))?;
    parse_backup_json(&bytes)
}

fn modified_secs(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs())
}

fn inspect_legacy_dir(app_name: &str, dir: PathBuf) -> Option<LegacyAppInstallation> {
    if !dir.is_dir() {
        return None;
    }
    let settings_path = dir.join("settings.json");
    let state_path = dir.join("state.json");
    let wl_path = workspace_state_path(&state_path, MixerWorkspace::WaveLink);
    let vm_path = workspace_state_path(&state_path, MixerWorkspace::Voicemeeter);
    let profiles_dir = dir.join("profiles");

    let has_settings = settings_path.is_file();
    let has_state = state_path.is_file();
    let has_workspaces = wl_path.is_file() || vm_path.is_file();

    let mut latest = 0u64;
    for candidate in [&settings_path, &state_path, &wl_path, &vm_path] {
        if candidate.is_file() {
            latest = latest.max(modified_secs(candidate));
        }
    }

    let mut profile_count = 0usize;
    if let Ok(entries) = fs::read_dir(&profiles_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            {
                profile_count += 1;
                latest = latest.max(modified_secs(&p));
            }
        }
    }

    if !has_settings && !has_state && !has_workspaces && profile_count == 0 {
        return None;
    }

    Some(LegacyAppInstallation {
        app_name: app_name.to_owned(),
        data_dir: dir,
        has_settings,
        has_state,
        has_workspaces,
        profile_count,
        latest_modified_secs: latest,
    })
}

/// Scans standard `%LOCALAPPDATA%` (or fallback `.audlink-data` / `.audiorist-data`) locations
/// for previous AudLink / Audiorist installations, newest modified first.
pub fn detect_legacy_installations() -> Vec<LegacyAppInstallation> {
    let local_appdata = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    detect_legacy_installations_in(local_appdata.as_deref(), None)
}

pub(crate) fn detect_legacy_installations_in(
    local_appdata: Option<&Path>,
    fallback_base: Option<&Path>,
) -> Vec<LegacyAppInstallation> {
    let mut found = Vec::new();
    for (app_name, folder_name, dot_folder) in LEGACY_APPS {
        let dir = match local_appdata {
            Some(base) => base.join(folder_name),
            None => match fallback_base {
                Some(base) => base.join(dot_folder),
                None => PathBuf::from(dot_folder),
            },
        };
        if let Some(info) = inspect_legacy_dir(app_name, dir) {
            found.push(info);
        }
    }
    found.sort_by(|a, b| {
        b.latest_modified_secs
            .cmp(&a.latest_modified_secs)
            .then_with(|| a.app_name.cmp(&b.app_name))
    });
    found
}

/// Loads all valid settings, mixer state, workspace snapshots, and profiles from a legacy
/// `AudLink`, `Audiorist`, or AudTato data directory without modifying the source folder.
pub fn read_backup_from_data_dir(dir: &Path, source_app: &str) -> Result<AppBackup> {
    if !dir.is_dir() {
        return Err(AudTatoError::validation(
            "folder",
            format!("directory not found: {}", dir.display()),
        ));
    }

    let settings_path = dir.join("settings.json");
    let settings = if settings_path.is_file() {
        match fs::metadata(&settings_path) {
            Ok(meta) if meta.len() <= MAX_BACKUP_BYTES as u64 => {
                match load_settings(&settings_path) {
                    Ok(parsed) => match validate_user_settings(&parsed) {
                        Ok(()) => Some(parsed),
                        Err(err) => {
                            warn!(
                                "ignoring invalid settings in {}: {err}",
                                settings_path.display()
                            );
                            None
                        }
                    },
                    Err(err) => {
                        warn!("ignoring unreadable {}: {err}", settings_path.display());
                        None
                    }
                }
            }
            _ => None,
        }
    } else {
        None
    };

    let state_path = dir.join("state.json");
    let state = if state_path.is_file() {
        match fs::metadata(&state_path) {
            Ok(meta) if meta.len() <= MAX_BACKUP_BYTES as u64 => {
                load_mixer_state(&state_path).ok().flatten()
            }
            _ => None,
        }
    } else {
        None
    };

    let workspace_wavelink = load_workspace_snapshot(&state_path, MixerWorkspace::WaveLink)
        .map_err(|err| {
            warn!(
                "ignoring unreadable Wave Link workspace in {}: {err}",
                dir.display()
            )
        })
        .ok()
        .flatten();
    let workspace_voicemeeter = load_workspace_snapshot(&state_path, MixerWorkspace::Voicemeeter)
        .map_err(|err| {
            warn!(
                "ignoring unreadable Voicemeeter workspace in {}: {err}",
                dir.display()
            )
        })
        .ok()
        .flatten();

    let mut profiles = Vec::new();
    let mut seen_names = HashSet::new();
    let profiles_dir = dir.join("profiles");
    if profiles_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&profiles_dir) {
            let mut paths: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                })
                .collect();
            paths.sort();

            for path in paths {
                if profiles.len() >= MAX_BACKUP_PROFILES {
                    break;
                }
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                if meta.len() > MAX_BACKUP_BYTES as u64 {
                    continue;
                }
                let Ok(bytes) = fs::read(&path) else {
                    continue;
                };
                let mut profile: Profile = match serde_json::from_slice(&bytes) {
                    Ok(p) => p,
                    Err(err) => {
                        warn!("ignoring corrupt profile {}: {err}", path.display());
                        continue;
                    }
                };
                let Ok(valid_name) = validate_profile_name(&profile.name) else {
                    continue;
                };
                profile.name = valid_name;
                strip_stale_pids(&mut profile.snapshot.channels);
                if let Err(err) = validate_mixer_snapshot(&profile.snapshot) {
                    warn!("ignoring invalid profile {}: {err}", path.display());
                    continue;
                }
                if seen_names.insert(profile.name.to_ascii_lowercase()) {
                    profiles.push(profile);
                }
            }
        }
    }

    if settings.is_none()
        && state.is_none()
        && workspace_wavelink.is_none()
        && workspace_voicemeeter.is_none()
        && profiles.is_empty()
    {
        return Err(AudTatoError::validation(
            "folder",
            format!(
                "no valid AudTato/AudLink settings, mixer state, or profiles found in {}",
                dir.display()
            ),
        ));
    }

    let app = if source_app.trim().is_empty() {
        "AudLink / Legacy Folder".to_owned()
    } else {
        source_app.trim().to_owned()
    };

    let mut backup = AppBackup {
        schema_version: BACKUP_SCHEMA_VERSION,
        app,
        app_version: String::new(),
        exported_at_ms: unix_timestamp_ms(),
        settings,
        state,
        workspace_wavelink,
        workspace_voicemeeter,
        profiles,
    };
    validate_and_normalize_backup(&mut backup)?;
    Ok(backup)
}

fn disable_all_plugins(snapshot: &mut MixerSnapshot) -> usize {
    let mut bypassed = 0usize;
    for ch in &mut snapshot.channels {
        for slot in &mut ch.plugins {
            if slot.enabled {
                slot.enabled = false;
                bypassed += 1;
            }
        }
    }
    bypassed
}

fn ensure_backup_safety_profile(service: &MixerService) -> Result<()> {
    let exists = service
        .list_profiles()?
        .iter()
        .any(|p| p.name.eq_ignore_ascii_case(BACKUP_SAFETY_PROFILE));
    if !exists {
        let live_snapshot = service.state_snapshot().to_snapshot();
        service.import_profile(Profile {
            name: BACKUP_SAFETY_PROFILE.to_owned(),
            updated_at_ms: unix_timestamp_ms(),
            snapshot: live_snapshot,
        })?;
    }
    Ok(())
}

/// Applies a validated [`AppBackup`] onto `service` and workspace storage, creating a
/// `"Before Backup Import"` safety profile first and bypassing missing VST plugins if needed.
pub fn apply_backup_to_service(
    backup: &AppBackup,
    source_kind: ImportSourceKind,
    service: &MixerService,
    persist_workspace: &mut dyn FnMut(MixerWorkspace, &MixerSnapshot) -> Result<()>,
) -> Result<BackupImportSummary> {
    let mut warnings = Vec::new();
    let mut channels_imported = 0usize;
    let mut sound_pads_imported = 0usize;
    let mut workspaces_imported = 0usize;
    let mut profiles_imported = 0usize;
    let mut bypassed_plugins = 0usize;

    if backup.state.is_some() {
        ensure_backup_safety_profile(service)?;
    }

    for profile in &backup.profiles {
        service.import_profile(profile.clone())?;
        profiles_imported += 1;
    }

    if let Some(wl) = &backup.workspace_wavelink {
        let mut clean = wl.clone();
        strip_stale_pids(&mut clean.channels);
        persist_workspace(MixerWorkspace::WaveLink, &clean)?;
        workspaces_imported += 1;
    }
    if let Some(vm) = &backup.workspace_voicemeeter {
        let mut clean = vm.clone();
        strip_stale_pids(&mut clean.channels);
        persist_workspace(MixerWorkspace::Voicemeeter, &clean)?;
        workspaces_imported += 1;
    }

    if let Some(persisted) = &backup.state {
        let mut snapshot = persisted.mixer.to_snapshot();
        strip_stale_pids(&mut snapshot.channels);
        channels_imported = snapshot.channels.len();

        let applied = service
            .replace_mixer_snapshot(snapshot.clone(), persisted.mixer.active_profile.clone());
        if let Err(err) = applied {
            let has_enabled_plugins = snapshot
                .channels
                .iter()
                .any(|c| c.plugins.iter().any(|p| p.enabled));
            if has_enabled_plugins {
                let mut safe_snapshot = snapshot;
                bypassed_plugins = disable_all_plugins(&mut safe_snapshot);
                service.replace_mixer_snapshot(
                    safe_snapshot,
                    persisted.mixer.active_profile.clone(),
                )?;
                warnings.push(format!(
                    "Bypassed {bypassed_plugins} saved plugin slot(s) that could not load on this PC ({err})."
                ));
            } else {
                return Err(err);
            }
        }

        service.set_sound_pads(persisted.sound_pads.clone())?;
        sound_pads_imported = persisted.sound_pads.len();
    }

    if let Some(settings) = &backup.settings {
        service.set_plugin_scan_dirs(settings.vst_scan_paths.clone());
        service.set_telemetry_power_mode(settings.low_resource_mode, false);

        if !service.state_snapshot().master.voicemeeter_mode {
            let device_id = settings
                .secondary_speakers_device_id
                .clone()
                .unwrap_or_default();
            if let Err(err) = service.update_banana_bus(
                BananaBus::A2,
                BusPatch {
                    output_device_id: Some(device_id),
                    dual_output_mode: Some(settings.dual_output_mode),
                    dual_output_mirror_audition: Some(true),
                    ..Default::default()
                },
            ) {
                warnings.push(format!("Could not apply dual-output device setting: {err}"));
            }
        }

        let desired_engine = AudioEngineConfig {
            sample_rate: settings.sample_rate,
            buffer_frames: settings.buffer_frames,
            exclusive_mode: settings.exclusive_mode,
            safe_buffer_mode: settings.safe_buffer_mode,
        };
        if desired_engine != service.state_snapshot().engine {
            if let Err(err) = service.reconfigure_engine(desired_engine) {
                warnings.push(format!(
                    "Saved settings imported, but audio engine stayed on current format ({err})."
                ));
            }
        }
    }

    Ok(BackupImportSummary {
        source_app: backup.app.clone(),
        source_kind,
        imported_settings: backup.settings.is_some(),
        imported_mixer_state: backup.state.is_some(),
        channels_imported,
        sound_pads_imported,
        workspaces_imported,
        profiles_imported,
        bypassed_plugins,
        warnings,
    })
}

fn target_has_existing_data(target: &BackupPaths) -> bool {
    target.settings_path.exists()
        || target.state_path.exists()
        || workspace_state_path(&target.state_path, MixerWorkspace::WaveLink).exists()
        || workspace_state_path(&target.state_path, MixerWorkspace::Voicemeeter).exists()
}

fn copy_legacy_ui_prefs(legacy_dir: &Path, target_app_dir: &Path) {
    let src = legacy_dir.join("ui-prefs.json");
    let dst = target_app_dir.join("ui-prefs.json");
    if !src.is_file() || dst.exists() {
        return;
    }
    let Ok(meta) = fs::metadata(&src) else {
        return;
    };
    if meta.len() > MAX_UI_PREFS_BYTES {
        return;
    }
    let Ok(raw) = fs::read_to_string(&src) else {
        return;
    };
    if let Ok(prefs) = serde_json::from_str::<UiPrefs>(&raw) {
        let _ = write_json_atomic(&dst, &prefs);
    }
}

/// Automatically imports existing **AudLink** or **Audiorist** settings, mixer state,
/// workspaces, and profiles when AudTato launches for the first time with no saved files yet.
/// Legacy source files are never deleted or modified.
pub fn maybe_auto_migrate_legacy_data(target: &BackupPaths) -> Result<Option<AutoMigrationReport>> {
    let local_appdata = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    maybe_auto_migrate_legacy_data_from(target, local_appdata.as_deref(), None, true)
}

pub(crate) fn maybe_auto_migrate_legacy_data_from(
    target: &BackupPaths,
    local_appdata: Option<&Path>,
    fallback_base: Option<&Path>,
    update_startup_registry: bool,
) -> Result<Option<AutoMigrationReport>> {
    if target_has_existing_data(target) {
        return Ok(None);
    }

    let candidates = detect_legacy_installations_in(local_appdata, fallback_base);
    if candidates.is_empty() {
        return Ok(None);
    }

    for legacy in candidates {
        let backup = match read_backup_from_data_dir(&legacy.data_dir, &legacy.app_name) {
            Ok(b) => b,
            Err(err) => {
                warn!(
                    "skipping unreadable legacy {} data at {}: {err}",
                    legacy.app_name,
                    legacy.data_dir.display()
                );
                continue;
            }
        };

        if let Some(settings) = &backup.settings {
            save_settings(&target.settings_path, settings)?;
        }
        if let Some(state) = &backup.state {
            save_mixer_state(&target.state_path, state)?;
        }
        let mut workspaces_imported = 0usize;
        if let Some(wl) = &backup.workspace_wavelink {
            save_workspace_snapshot(&target.state_path, MixerWorkspace::WaveLink, wl)?;
            workspaces_imported += 1;
        }
        if let Some(vm) = &backup.workspace_voicemeeter {
            save_workspace_snapshot(&target.state_path, MixerWorkspace::Voicemeeter, vm)?;
            workspaces_imported += 1;
        }

        let mut profiles_imported = 0usize;
        if !backup.profiles.is_empty() {
            let repo = JsonFileProfileRepository::new(&target.profiles_dir)?;
            for profile in &backup.profiles {
                repo.save_profile(profile.clone())?;
                profiles_imported += 1;
            }
        }

        copy_legacy_ui_prefs(&legacy.data_dir, &target.app_dir);

        if update_startup_registry {
            if let Some(settings) = &backup.settings {
                if settings.launch_at_startup {
                    let _ = set_startup_enabled(true, settings.start_minimized);
                }
            }
        }

        let summary = BackupImportSummary {
            source_app: legacy.app_name.clone(),
            source_kind: ImportSourceKind::LegacyDirectory,
            imported_settings: backup.settings.is_some(),
            imported_mixer_state: backup.state.is_some(),
            channels_imported: backup.state.as_ref().map_or(0, |s| s.mixer.channels.len()),
            sound_pads_imported: backup.state.as_ref().map_or(0, |s| s.sound_pads.len()),
            workspaces_imported,
            profiles_imported,
            bypassed_plugins: 0,
            warnings: Vec::new(),
        };

        return Ok(Some(AutoMigrationReport {
            source_app: legacy.app_name,
            source_dir: legacy.data_dir,
            summary,
        }));
    }

    Ok(None)
}

/// Formats a concise toast/log notice summarizing what was imported.
pub fn format_import_summary(summary: &BackupImportSummary) -> String {
    let mut parts = Vec::new();
    if summary.imported_settings {
        parts.push("settings".to_owned());
    }
    if summary.imported_mixer_state {
        parts.push(format!("{} channels", summary.channels_imported));
    }
    if summary.workspaces_imported > 0 {
        parts.push(format!("{} workspace(s)", summary.workspaces_imported));
    }
    if summary.profiles_imported > 0 {
        parts.push(format!("{} profile(s)", summary.profiles_imported));
    }
    let detail = if parts.is_empty() {
        "data".to_owned()
    } else {
        parts.join(", ")
    };
    let mut msg = format!("Imported from {}: {detail}", summary.source_app);
    if summary.bypassed_plugins > 0 {
        msg.push_str(&format!(
            " ({} unavailable plugin(s) bypassed)",
            summary.bypassed_plugins
        ));
    }
    msg
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parking_lot::Mutex;

    use super::*;
    use crate::audio::MockAudioBackend;
    use crate::domain::models::{
        DualOutputMode, MixerState, PluginFormat, PluginSlotState, SoundPad,
    };
    use crate::domain::ports::AudioBackend;
    use crate::storage::InMemoryProfileRepository;
    use crate::system::settings::{MixerLayout, ThemeId};

    fn make_service_with_state(state: MixerState) -> Arc<MixerService> {
        let audio = Arc::new(MockAudioBackend::new());
        audio.start(&state.engine, &state).unwrap();
        let profiles = Arc::new(InMemoryProfileRepository::new());
        Arc::new(MixerService::new(state, audio, profiles).unwrap())
    }

    #[test]
    fn full_backup_roundtrips_through_disk_and_live_service() {
        let dir = tempfile::tempdir().unwrap();
        let source_state_path = dir.path().join("src").join("state.json");

        let mut mixer = MixerState::default_studio();
        mixer.channels[0].name = "Broadcast Mic".into();
        mixer.channels[0].monitor_gain_db = -4.5;
        mixer.channels[1].source = AudioSource::Application {
            process_name: "Discord.exe".into(),
            pid: Some(4242),
            isolated_device_id: None,
            isolated_device_name: None,
        };
        let mut wl = mixer.clone();
        wl.channels[0].stream_gain_db = -2.0;
        save_workspace_snapshot(
            &source_state_path,
            MixerWorkspace::WaveLink,
            &wl.to_snapshot(),
        )
        .unwrap();

        let source_svc = make_service_with_state(mixer);
        source_svc.save_profile("StreamRig").unwrap();
        let mut pads = SoundPad::builtin_pads();
        pads[0].volume_db = -8.0;
        source_svc.set_sound_pads(pads.clone()).unwrap();

        let mut settings = UserSettings {
            sample_rate: 96_000,
            buffer_frames: 512,
            exclusive_mode: true,
            secondary_speakers_device_id: Some("speakers-2".into()),
            dual_output_mode: DualOutputMode::Both,
            vst_scan_paths: vec![r"D:\Audio\VST3".into()],
            ..UserSettings::default()
        };
        settings.set_theme(ThemeId::TokyoNight);

        let backup = build_app_backup(&settings, &source_svc, &source_state_path).unwrap();
        let backup_file = dir.path().join("audtato-backup.json");
        write_backup_file(&backup_file, &backup).unwrap();

        let (loaded, kind) = read_backup_file(&backup_file).unwrap();
        assert_eq!(kind, ImportSourceKind::FullBackup);
        assert_eq!(loaded.settings, Some(settings));
        assert!(loaded.workspace_wavelink.is_some());
        assert_eq!(loaded.profiles.len(), 1);
        assert!(matches!(
            loaded.state.as_ref().unwrap().mixer.channels[1].source,
            AudioSource::Application { pid: None, .. }
        ));

        let dest_svc = make_service_with_state(MixerState::default_studio());
        let saved_workspaces = Mutex::new(Vec::new());
        let summary = apply_backup_to_service(&loaded, kind, &dest_svc, &mut |ws, snap| {
            saved_workspaces.lock().push((ws, snap.clone()));
            Ok(())
        })
        .unwrap();

        assert!(summary.imported_settings);
        assert!(summary.imported_mixer_state);
        assert_eq!(summary.workspaces_imported, 1);
        assert_eq!(summary.profiles_imported, 1);
        assert_eq!(summary.bypassed_plugins, 0);

        let live = dest_svc.state_snapshot();
        assert_eq!(live.channels[0].name, "Broadcast Mic");
        assert_eq!(live.channels[0].monitor_gain_db, -4.5);
        assert_eq!(live.engine.sample_rate, 96_000);
        assert_eq!(live.engine.buffer_frames, 512);
        assert_eq!(
            live.master.a2.output_device_id.as_deref(),
            Some("speakers-2")
        );
        assert_eq!(dest_svc.sound_pads(), pads);
        assert!(dest_svc
            .find_profile_snapshot(BACKUP_SAFETY_PROFILE)
            .unwrap()
            .is_some());
        assert!(dest_svc
            .find_profile_snapshot("StreamRig")
            .unwrap()
            .is_some());
        assert_eq!(saved_workspaces.lock().len(), 1);
    }

    #[test]
    fn standalone_settings_and_state_json_import_cleanly() {
        let legacy_settings_json =
            br#"{"dark_theme": false, "horizontal_mixer": true, "sample_rate": 44100}"#;
        let (parsed_settings, kind) = parse_backup_json(legacy_settings_json).unwrap();
        assert_eq!(kind, ImportSourceKind::StandaloneSettings);
        let s = parsed_settings.settings.unwrap();
        assert_eq!(s.effective_theme(), ThemeId::StudioLight);
        assert_eq!(s.effective_mixer_layout(), MixerLayout::Horizontal);
        assert_eq!(s.sample_rate, 44_100);
        assert!(parsed_settings.state.is_none());

        let mut mixer = MixerState::default_studio();
        mixer.channels[0].name = "Old AudLink Mic".into();
        let state_json = serde_json::to_vec(&PersistedState {
            mixer,
            sound_pads: SoundPad::builtin_pads(),
        })
        .unwrap();
        let (parsed_state, kind) = parse_backup_json(&state_json).unwrap();
        assert_eq!(kind, ImportSourceKind::StandaloneState);
        assert_eq!(
            parsed_state.state.unwrap().mixer.channels[0].name,
            "Old AudLink Mic"
        );
        assert!(parsed_state.settings.is_none());
    }

    #[test]
    fn rejects_invalid_unrelated_oversized_and_unsafe_backups() {
        // Empty, non-object, empty object, and unrelated JSON must all be rejected.
        for bad in [
            b"".as_slice(),
            b"[]",
            b"{}",
            br#"{"name": "some-npm-package", "version": "1.0.0"}"#,
            br#"{"schema_version": 99, "settings": {}}"#,
            br#"{"schema_version": 1}"#,
            br#"{"sample_rate": 12345}"#,
        ] {
            assert!(
                parse_backup_json(bad).is_err(),
                "unexpectedly accepted {}",
                String::from_utf8_lossy(bad)
            );
        }

        // Oversized buffer rejected before parsing.
        let oversized = vec![b' '; MAX_BACKUP_BYTES + 1];
        assert!(parse_backup_json(&oversized).is_err());

        // Path traversal or duplicate profile names rejected.
        let bad_profile = serde_json::to_vec(&AppBackup {
            schema_version: BACKUP_SCHEMA_VERSION,
            app: "AudLink".into(),
            app_version: "0.2.0".into(),
            exported_at_ms: 1,
            settings: None,
            state: None,
            workspace_wavelink: None,
            workspace_voicemeeter: None,
            profiles: vec![Profile {
                name: "../escape".into(),
                updated_at_ms: 1,
                snapshot: MixerState::default_studio().to_snapshot(),
            }],
        })
        .unwrap();
        assert!(parse_backup_json(&bad_profile).is_err());

        let dup_profiles = serde_json::to_vec(&AppBackup {
            schema_version: BACKUP_SCHEMA_VERSION,
            app: "AudLink".into(),
            app_version: "0.2.0".into(),
            exported_at_ms: 1,
            settings: None,
            state: None,
            workspace_wavelink: None,
            workspace_voicemeeter: None,
            profiles: vec![
                Profile {
                    name: "Studio".into(),
                    updated_at_ms: 1,
                    snapshot: MixerState::default_studio().to_snapshot(),
                },
                Profile {
                    name: "studio".into(),
                    updated_at_ms: 2,
                    snapshot: MixerState::default_studio().to_snapshot(),
                },
            ],
        })
        .unwrap();
        assert!(parse_backup_json(&dup_profiles).is_err());
    }

    #[test]
    fn detects_legacy_installations_and_migrates_once_non_destructively() {
        let root = tempfile::tempdir().unwrap();
        let local_app = root.path().join("LocalAppData");
        let audlink = local_app.join("AudLink");
        let audiorist = local_app.join("Audiorist");

        // Populate AudLink with settings, mixer state, Wave Link workspace, UI prefs, and a profile.
        let mut settings = UserSettings {
            onboarding_completed: true,
            sample_rate: 96_000,
            ..UserSettings::default()
        };
        settings.set_theme(ThemeId::Nord);
        save_settings(&audlink.join("settings.json"), &settings).unwrap();

        let mut mixer = MixerState::default_studio();
        mixer.channels[0].name = "AudLink Mic".into();
        let persisted = PersistedState {
            mixer: mixer.clone(),
            sound_pads: SoundPad::builtin_pads(),
        };
        save_mixer_state(&audlink.join("state.json"), &persisted).unwrap();
        save_workspace_snapshot(
            &audlink.join("state.json"),
            MixerWorkspace::WaveLink,
            &mixer.to_snapshot(),
        )
        .unwrap();
        let legacy_profiles = JsonFileProfileRepository::new(audlink.join("profiles")).unwrap();
        legacy_profiles
            .save_profile(Profile {
                name: "AudLink Custom".into(),
                updated_at_ms: 100,
                snapshot: mixer.to_snapshot(),
            })
            .unwrap();
        write_json_atomic(
            &audlink.join("ui-prefs.json"),
            &UiPrefs {
                appearance: crate::ui::design::theme::Appearance::Dark,
                ui_mode: crate::ui::model::UiMode::Pro,
            },
        )
        .unwrap();

        // Audiorist exists too, empty except for an invalid file -> ignored by detector.
        fs::create_dir_all(&audiorist).unwrap();
        fs::write(audiorist.join("notes.txt"), "ignore").unwrap();

        let detected = detect_legacy_installations_in(Some(&local_app), None);
        assert_eq!(detected.len(), 1);
        assert_eq!(detected[0].app_name, "AudLink");
        assert!(detected[0].has_settings);
        assert!(detected[0].has_state);
        assert!(detected[0].has_workspaces);
        assert_eq!(detected[0].profile_count, 1);

        // First-launch migration into empty AudTato directory succeeds and preserves AudLink source.
        let audtato_dir = local_app.join("AudTato");
        let target = BackupPaths::in_dir(&audtato_dir);
        let report = maybe_auto_migrate_legacy_data_from(&target, Some(&local_app), None, false)
            .unwrap()
            .expect("should auto-migrate from AudLink");
        assert_eq!(report.source_app, "AudLink");
        assert!(report.summary.imported_settings);
        assert!(report.summary.imported_mixer_state);
        assert_eq!(report.summary.workspaces_imported, 1);
        assert_eq!(report.summary.profiles_imported, 1);

        assert_eq!(load_settings(&target.settings_path).unwrap(), settings);
        assert_eq!(
            load_mixer_state(&target.state_path)
                .unwrap()
                .unwrap()
                .mixer
                .channels[0]
                .name,
            "AudLink Mic"
        );
        assert!(target.app_dir.join("ui-prefs.json").is_file());
        let migrated_profiles = JsonFileProfileRepository::new(&target.profiles_dir).unwrap();
        assert!(migrated_profiles
            .get_profile("AudLink Custom")
            .unwrap()
            .is_some());
        // Source AudLink files remain untouched.
        assert!(audlink.join("settings.json").is_file());
        assert!(audlink.join("state.json").is_file());

        // Second launch must not overwrite existing AudTato files.
        let second =
            maybe_auto_migrate_legacy_data_from(&target, Some(&local_app), None, false).unwrap();
        assert!(second.is_none());
    }

    #[test]
    fn missing_plugin_slot_is_gracefully_bypassed_on_live_import() {
        let mut mixer = MixerState::default_studio();
        mixer.channels[0].plugins.push(PluginSlotState {
            slot_id: uuid::Uuid::new_v4(),
            plugin_id: "vst3:missing".into(),
            name: "MissingVST".into(),
            format: PluginFormat::Vst3,
            path: "Z:/not/there/MissingVST.vst3".into(),
            enabled: true,
            parameters: Vec::new(),
        });

        let backup = AppBackup {
            schema_version: BACKUP_SCHEMA_VERSION,
            app: "AudLink".into(),
            app_version: "0.2.0".into(),
            exported_at_ms: 1,
            settings: None,
            state: Some(PersistedState {
                mixer,
                sound_pads: SoundPad::builtin_pads(),
            }),
            workspace_wavelink: None,
            workspace_voicemeeter: None,
            profiles: Vec::new(),
        };

        let svc = make_service_with_state(MixerState::default_studio());
        let summary =
            apply_backup_to_service(&backup, ImportSourceKind::FullBackup, &svc, &mut |_, _| {
                Ok(())
            })
            .unwrap();
        assert_eq!(summary.bypassed_plugins, 1);
        assert_eq!(summary.warnings.len(), 1);
        let live = svc.state_snapshot();
        assert_eq!(live.channels[0].plugins.len(), 1);
        assert!(!live.channels[0].plugins[0].enabled);
    }
}
