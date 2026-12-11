//! Persistent user preferences stored as `%LOCALAPPDATA%\AudLink\settings.json`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::domain::models::DualOutputMode;
use crate::error::{AudLinkError, Result};

/// Win32-compatible modifier bitmask flags for [`KeybindEntry::modifiers`].
pub const HOTKEY_MOD_ALT: u32 = 1;
pub const HOTKEY_MOD_CTRL: u32 = 2;
pub const HOTKEY_MOD_SHIFT: u32 = 4;
pub const HOTKEY_MOD_WIN: u32 = 8;

/// Studio visual theme presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeId {
    #[default]
    ObsidianPro,
    StudioLight,
    MidnightSlate,
    WarmCarbon,
    EmeraldConsole,
    RosewoodStudio,
}

impl ThemeId {
    pub const ALL: [ThemeId; 6] = [
        Self::ObsidianPro,
        Self::StudioLight,
        Self::MidnightSlate,
        Self::WarmCarbon,
        Self::EmeraldConsole,
        Self::RosewoodStudio,
    ];

    pub const fn is_dark(self) -> bool {
        !matches!(self, Self::StudioLight)
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ObsidianPro => "Obsidian Pro",
            Self::StudioLight => "Studio Light",
            Self::MidnightSlate => "Midnight Slate",
            Self::WarmCarbon => "Warm Carbon",
            Self::EmeraldConsole => "Emerald Console",
            Self::RosewoodStudio => "Rosewood Studio",
        }
    }
}

/// Global hotkey actions dispatched by [`crate::system::hotkeys::GlobalHotkeyManager`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyAction {
    ToggleMicMute,
    CycleAudition,
    CycleDualOutput,
    ToggleRecording,
    ToggleMiniMode,
    ShowHideWindow,
    TriggerSoundPad(u8),
}

/// Persisted global shortcut binding (`modifiers`: `1=Alt, 2=Ctrl, 4=Shift, 8=Win`, `vk`: Win32 VK).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeybindEntry {
    pub action: HotkeyAction,
    pub modifiers: u32,
    pub vk: u32,
    pub label: String,
}

/// Default studio global hotkeys (all `Ctrl+Shift+<Key>` to avoid common app collisions).
pub fn default_keybinds() -> Vec<KeybindEntry> {
    let ctrl_shift = HOTKEY_MOD_CTRL | HOTKEY_MOD_SHIFT;
    vec![
        KeybindEntry {
            action: HotkeyAction::ToggleMicMute,
            modifiers: ctrl_shift,
            vk: 0x4D, // 'M'
            label: "Ctrl+Shift+M".to_owned(),
        },
        KeybindEntry {
            action: HotkeyAction::CycleAudition,
            modifiers: ctrl_shift,
            vk: 0x48, // 'H'
            label: "Ctrl+Shift+H".to_owned(),
        },
        KeybindEntry {
            action: HotkeyAction::CycleDualOutput,
            modifiers: ctrl_shift,
            vk: 0x4F, // 'O'
            label: "Ctrl+Shift+O".to_owned(),
        },
        KeybindEntry {
            action: HotkeyAction::ToggleRecording,
            modifiers: ctrl_shift,
            vk: 0x52, // 'R'
            label: "Ctrl+Shift+R".to_owned(),
        },
        KeybindEntry {
            action: HotkeyAction::ToggleMiniMode,
            modifiers: ctrl_shift,
            vk: 0x57, // 'W'
            label: "Ctrl+Shift+W".to_owned(),
        },
        KeybindEntry {
            action: HotkeyAction::ShowHideWindow,
            modifiers: ctrl_shift,
            vk: 0x41, // 'A'
            label: "Ctrl+Shift+A".to_owned(),
        },
    ]
}

/// User-facing application settings. Every field has a serde default so older
/// or partial files keep loading after new settings are added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserSettings {
    pub launch_at_startup: bool,
    pub minimize_to_tray: bool,
    pub close_to_tray: bool,
    pub start_minimized: bool,
    pub dark_theme: bool,
    pub theme_id: Option<ThemeId>,
    pub keybinds: Vec<KeybindEntry>,
    pub pro_mode: bool,
    pub mini_mode: bool,
    pub horizontal_mixer: bool,
    pub voicemeeter_mode: bool,
    pub audiophile_mode: bool,
    pub secondary_speakers_device_id: Option<String>,
    pub dual_output_mode: DualOutputMode,
    pub onboarding_completed: bool,
    pub recordings_dir: Option<String>,
    pub vst_scan_paths: Vec<String>,
    pub sample_rate: u32,
    pub buffer_frames: u32,
    pub exclusive_mode: bool,
    /// Opt-in: check GitHub Releases once at launch (never polls).
    pub auto_update: bool,
}

impl UserSettings {
    /// Resolves the active theme, preserving legacy `dark_theme: false` -> `StudioLight`
    /// when `theme_id` has not yet been explicitly stored.
    pub const fn effective_theme(&self) -> ThemeId {
        match self.theme_id {
            Some(theme) => theme,
            None if !self.dark_theme => ThemeId::StudioLight,
            None => ThemeId::ObsidianPro,
        }
    }

    /// Sets `theme_id` while keeping legacy `dark_theme` synchronized.
    pub fn set_theme(&mut self, theme: ThemeId) {
        self.theme_id = Some(theme);
        self.dark_theme = theme.is_dark();
    }
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            launch_at_startup: false,
            minimize_to_tray: false,
            close_to_tray: true,
            start_minimized: false,
            dark_theme: true,
            theme_id: None,
            keybinds: default_keybinds(),
            pro_mode: false,
            mini_mode: false,
            horizontal_mixer: false,
            voicemeeter_mode: false,
            audiophile_mode: false,
            secondary_speakers_device_id: None,
            dual_output_mode: DualOutputMode::Primary,
            onboarding_completed: false,
            recordings_dir: None,
            vst_scan_paths: Vec::new(),
            sample_rate: 48_000,
            buffer_frames: 256,
            exclusive_mode: false,
            auto_update: false,
        }
    }
}

/// `%LOCALAPPDATA%\AudLink`, falling back to a relative `.audlink-data`
/// when the variable is unset or empty.
pub fn app_data_dir() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        Some(base) => PathBuf::from(base).join("AudLink"),
        None => PathBuf::from(".audlink-data"),
    }
}

/// `<app_data_dir>/settings.json`.
pub fn default_settings_path() -> PathBuf {
    app_data_dir().join("settings.json")
}

/// Loads settings; a missing file yields defaults, a corrupt file is an error.
pub fn load_settings(path: &Path) -> Result<UserSettings> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| {
            AudLinkError::Storage(format!("invalid settings {}: {e}", path.display()))
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(UserSettings::default()),
        Err(e) => Err(AudLinkError::Storage(format!(
            "cannot read settings {}: {e}",
            path.display()
        ))),
    }
}

/// Atomically persists settings (write to a sibling temp file, then rename).
pub fn save_settings(path: &Path, settings: &UserSettings) -> Result<()> {
    write_json_atomic(path, settings)
}

/// Pretty-prints `value` to `<path>.json.tmp`, then renames it over `path`.
pub(crate) fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let storage = |what: &str, e: &dyn std::fmt::Display| {
        AudLinkError::Storage(format!("{what} {}: {e}", path.display()))
    };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| storage("cannot create dir for", &e))?;
    }
    let json = serde_json::to_vec_pretty(value).map_err(|e| storage("cannot encode", &e))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| storage("cannot write", &e))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        storage("cannot replace", &e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_settings_new_flags_default_and_roundtrip_cleanly() {
        let legacy: UserSettings = serde_json::from_str("{}").expect("legacy empty json");
        assert!(!legacy.voicemeeter_mode);
        assert!(!legacy.audiophile_mode);
        assert_eq!(legacy.secondary_speakers_device_id, None);
        assert_eq!(legacy.dual_output_mode, DualOutputMode::Primary);
        assert!(!legacy.horizontal_mixer);
        assert!(!legacy.minimize_to_tray);
        assert!(legacy.close_to_tray);
        assert!(!legacy.auto_update, "auto-update must stay opt-in");
        assert_eq!(legacy.effective_theme(), ThemeId::ObsidianPro);
        assert_eq!(legacy.keybinds, default_keybinds());

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        let custom = UserSettings {
            voicemeeter_mode: true,
            audiophile_mode: true,
            secondary_speakers_device_id: Some("dev-speakers".into()),
            dual_output_mode: DualOutputMode::Both,
            horizontal_mixer: true,
            ..UserSettings::default()
        };
        save_settings(&path, &custom).expect("save");
        let loaded = load_settings(&path).expect("load");
        assert_eq!(loaded, custom);
    }

    #[test]
    fn theme_id_migration_and_keybind_roundtrip() {
        // Legacy `dark_theme: false` with absent `theme_id` maps to `StudioLight`.
        let legacy_light: UserSettings =
            serde_json::from_str(r#"{"dark_theme": false}"#).expect("legacy light");
        assert_eq!(legacy_light.theme_id, None);
        assert_eq!(legacy_light.effective_theme(), ThemeId::StudioLight);

        // Legacy `dark_theme: true` with absent `theme_id` maps to `ObsidianPro`.
        let legacy_dark: UserSettings =
            serde_json::from_str(r#"{"dark_theme": true}"#).expect("legacy dark");
        assert_eq!(legacy_dark.effective_theme(), ThemeId::ObsidianPro);

        // Explicit `theme_id` wins over legacy `dark_theme` and roundtrips across all 6 variants.
        for theme in ThemeId::ALL {
            let mut s = UserSettings::default();
            s.set_theme(theme);
            assert_eq!(s.effective_theme(), theme);
            assert_eq!(s.dark_theme, theme.is_dark());
            let json = serde_json::to_string(&s).expect("serialize");
            let decoded: UserSettings = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(decoded.effective_theme(), theme);
        }

        // Custom keybinds including `TriggerSoundPad(u8)` roundtrip cleanly.
        let mut s = UserSettings::default();
        s.keybinds.push(KeybindEntry {
            action: HotkeyAction::TriggerSoundPad(3),
            modifiers: HOTKEY_MOD_CTRL | HOTKEY_MOD_ALT,
            vk: 0x70, // F1
            label: "Ctrl+Alt+F1".to_owned(),
        });
        let json = serde_json::to_string(&s).expect("serialize keybinds");
        let decoded: UserSettings = serde_json::from_str(&json).expect("deserialize keybinds");
        assert_eq!(decoded.keybinds, s.keybinds);
    }
}
