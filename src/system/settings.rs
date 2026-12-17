//! Persistent user preferences stored as `%LOCALAPPDATA%\AudTato\settings.json`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::domain::models::DualOutputMode;
use crate::error::{AudTatoError, Result};

/// Win32-compatible modifier bitmask flags for [`KeybindEntry::modifiers`].
pub const HOTKEY_MOD_ALT: u32 = 1;
pub const HOTKEY_MOD_CTRL: u32 = 2;
pub const HOTKEY_MOD_SHIFT: u32 = 4;
pub const HOTKEY_MOD_WIN: u32 = 8;

/// Studio visual theme presets (legacy variants keep their serde names for old `settings.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeId {
    #[default]
    ObsidianPro,
    WaveCharcoal,
    StudioLight,
    MidnightSlate,
    WarmCarbon,
    EmeraldConsole,
    RosewoodStudio,
    CatppuccinMocha,
    CatppuccinMacchiato,
    CatppuccinFrappe,
    CatppuccinLatte,
    TokyoNight,
    Nord,
    Dracula,
    GruvboxDark,
    RosePine,
    EverforestDark,
}

/// Settings gallery display groups.
pub const THEME_GROUPS: [(&str, &[ThemeId]); 3] = [
    (
        "Catppuccin",
        &[
            ThemeId::CatppuccinMocha,
            ThemeId::CatppuccinMacchiato,
            ThemeId::CatppuccinFrappe,
            ThemeId::CatppuccinLatte,
        ],
    ),
    (
        "Iconic Palettes",
        &[
            ThemeId::TokyoNight,
            ThemeId::Nord,
            ThemeId::Dracula,
            ThemeId::GruvboxDark,
            ThemeId::RosePine,
            ThemeId::EverforestDark,
        ],
    ),
    (
        "Studio Classics",
        &[
            ThemeId::WaveCharcoal,
            ThemeId::ObsidianPro,
            ThemeId::StudioLight,
            ThemeId::MidnightSlate,
            ThemeId::WarmCarbon,
            ThemeId::EmeraldConsole,
            ThemeId::RosewoodStudio,
        ],
    ),
];

impl ThemeId {
    pub const ALL: [ThemeId; 17] = [
        Self::CatppuccinMocha,
        Self::CatppuccinMacchiato,
        Self::CatppuccinFrappe,
        Self::CatppuccinLatte,
        Self::TokyoNight,
        Self::Nord,
        Self::Dracula,
        Self::GruvboxDark,
        Self::RosePine,
        Self::EverforestDark,
        Self::WaveCharcoal,
        Self::ObsidianPro,
        Self::StudioLight,
        Self::MidnightSlate,
        Self::WarmCarbon,
        Self::EmeraldConsole,
        Self::RosewoodStudio,
    ];

    pub const fn is_dark(self) -> bool {
        !matches!(self, Self::StudioLight | Self::CatppuccinLatte)
    }

    /// Header dark/light flip. Studio Classics pair with Studio Light, every other dark
    /// theme with Latte; going dark restores `last_dark`, else Obsidian Pro / Mocha.
    pub fn appearance_flip(self, last_dark: Option<ThemeId>) -> ThemeId {
        match (self.is_dark(), last_dark) {
            (true, _) if THEME_GROUPS[2].1.contains(&self) => Self::StudioLight,
            (true, _) => Self::CatppuccinLatte,
            (false, Some(dark)) if dark.is_dark() => dark,
            (false, _) if matches!(self, Self::StudioLight) => Self::ObsidianPro,
            (false, _) => Self::CatppuccinMocha,
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ObsidianPro => "Obsidian Pro",
            Self::WaveCharcoal => "Wave Charcoal",
            Self::StudioLight => "Studio Light",
            Self::MidnightSlate => "Midnight Slate",
            Self::WarmCarbon => "Warm Carbon",
            Self::EmeraldConsole => "Emerald Console",
            Self::RosewoodStudio => "Rosewood Studio",
            Self::CatppuccinMocha => "Mocha",
            Self::CatppuccinMacchiato => "Macchiato",
            Self::CatppuccinFrappe => "Frappé",
            Self::CatppuccinLatte => "Latte",
            Self::TokyoNight => "Tokyo Night",
            Self::Nord => "Nord",
            Self::Dracula => "Dracula",
            Self::GruvboxDark => "Gruvbox Dark",
            Self::RosePine => "Rosé Pine",
            Self::EverforestDark => "Everforest Dark",
        }
    }
}

/// Optional accent override applied on top of any theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentColor {
    #[default]
    ThemeDefault,
    ElectricBlue,
    Mauve,
    SakuraPink,
    Mint,
    Cyan,
    Peach,
    Amber,
    Crimson,
}

impl AccentColor {
    pub const ALL: [AccentColor; 9] = [
        Self::ThemeDefault,
        Self::ElectricBlue,
        Self::Mauve,
        Self::SakuraPink,
        Self::Mint,
        Self::Cyan,
        Self::Peach,
        Self::Amber,
        Self::Crimson,
    ];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::ThemeDefault => "Theme Default",
            Self::ElectricBlue => "Electric Blue",
            Self::Mauve => "Mauve",
            Self::SakuraPink => "Sakura Pink",
            Self::Mint => "Mint",
            Self::Cyan => "Cyan",
            Self::Peach => "Peach",
            Self::Amber => "Amber",
            Self::Crimson => "Crimson",
        }
    }

    /// `0xRRGGBB` override, or `None` for the theme's own accent. Light themes get darker,
    /// more saturated variants so white text on solid accents stays legible.
    pub const fn resolve_hex(self, is_dark: bool) -> Option<u32> {
        let (dark, light) = match self {
            Self::ThemeDefault => return None,
            Self::ElectricBlue => (0x006EE6, 0x004EB3),
            Self::Mauve => (0xCBA6F7, 0x6D28D9),
            Self::SakuraPink => (0xF5A3C7, 0xAD1457),
            Self::Mint => (0x5EE6A8, 0x065F46),
            Self::Cyan => (0x67E8F9, 0x0C627A),
            Self::Peach => (0xFAB387, 0xA93608),
            Self::Amber => (0xFBBF24, 0x964405),
            Self::Crimson => (0xFF5A6E, 0xA81616),
        };
        Some(if is_dark { dark } else { light })
    }
}

/// Mixer page arrangement: Wave Link-style routing matrix or classic channel strips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MixerLayout {
    #[default]
    Matrix,
    Vertical,
    Horizontal,
}

/// How Voicemeeter Potato Virtual Input strips present live per-app Windows audio sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PotatoAppsDisplay {
    /// Scrollable inline sub-mixer inside the strip's fixed-height upper bay.
    #[default]
    InlineBay,
    /// Ultra-clean single-row `Apps (N)` pill that opens the dedicated Apps modal.
    CompactPill,
}

/// Visual renderer for the Studio Dock real-time 32-band FFT spectrum analyzer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpectrumStyle {
    /// Crisp 32-band logarithmic gradient RTA bars with ballistic peak-hold ticks.
    #[default]
    Bars,
    /// Smooth filled frequency contour curve (Pro-Q style) with peak trace.
    Curve,
    /// Symmetrical dual-axis spectrum mirror centered on the midline.
    Mirror,
}

/// Signal tapped by the Potato Studio Dock live spectrum analyzer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpectrumSource {
    #[default]
    Master,
    Selected,
}

/// Canonical GitHub Sponsors URL for AudTato support controls.
pub const GITHUB_SPONSORS_URL: &str = "https://github.com/sponsors/Ry0x7";
/// Canonical Ko-fi URL for AudTato support controls.
pub const KOFI_URL: &str = "https://ko-fi.com/ry0x7";
/// Minimum launched desktop sessions before showing the occasional support reminder.
pub const SUPPORT_PROMPT_MIN_LAUNCHES: u32 = 3;
/// Cooldown after clicking "Maybe later" or dismissing the banner (14 days).
pub const SUPPORT_PROMPT_LATER_SECS: u64 = 14 * 24 * 60 * 60;
/// Extended cooldown after opening GitHub Sponsors or Ko-fi (60 days).
pub const SUPPORT_PROMPT_THANKED_SECS: u64 = 60 * 24 * 60 * 60;

/// User response to the desktop GUI's occasional support reminder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupportPromptAction {
    Later,
    Supported,
    Never,
}

/// Non-nagging support reminder schedule persisted inside `settings.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SupportPromptState {
    pub launch_count: u32,
    pub snoozed_until_unix_secs: u64,
    pub dismissed_forever: bool,
}

impl SupportPromptState {
    /// Increments the persisted launch counter once per app startup.
    pub fn record_launch(&mut self) {
        self.launch_count = self.launch_count.saturating_add(1);
    }

    /// True when the user has launched at least 3 sessions and no opt-out or cooldown is active.
    pub const fn should_show(&self, now_unix_secs: u64) -> bool {
        !self.dismissed_forever
            && self.launch_count >= SUPPORT_PROMPT_MIN_LAUNCHES
            && now_unix_secs >= self.snoozed_until_unix_secs
    }

    /// Updates cooldown or opt-out flags after user interaction with support controls.
    pub const fn apply_action(&mut self, action: SupportPromptAction, now_unix_secs: u64) {
        match action {
            SupportPromptAction::Later => {
                self.snoozed_until_unix_secs =
                    now_unix_secs.saturating_add(SUPPORT_PROMPT_LATER_SECS);
            }
            SupportPromptAction::Supported => {
                self.snoozed_until_unix_secs =
                    now_unix_secs.saturating_add(SUPPORT_PROMPT_THANKED_SECS);
            }
            SupportPromptAction::Never => {
                self.dismissed_forever = true;
                self.snoozed_until_unix_secs = 0;
            }
        }
    }
}

/// Returns current UNIX epoch seconds safely without panicking on clock anomalies.
pub fn current_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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
    pub accent_color: AccentColor,
    pub keybinds: Vec<KeybindEntry>,
    pub pro_mode: bool,
    pub mini_mode: bool,
    /// Legacy pre-0.1.5 flag, still written so older builds keep their layout.
    pub horizontal_mixer: bool,
    pub mixer_layout: MixerLayout,
    /// Remembers the preferred Console orientation (`false` = Vertical, `true` = Horizontal)
    /// when toggling back and forth between Wave Link and Console looks.
    pub console_horizontal: bool,
    pub audiophile_mode: bool,
    pub secondary_speakers_device_id: Option<String>,
    pub dual_output_mode: DualOutputMode,
    pub onboarding_completed: bool,
    pub recordings_dir: Option<String>,
    pub vst_scan_paths: Vec<String>,
    pub sample_rate: u32,
    pub buffer_frames: u32,
    pub exclusive_mode: bool,
    /// Uses wider shared buffer + adaptive jitter cushion for laptop codecs & IEM mics.
    #[serde(default)]
    pub safe_buffer_mode: bool,
    /// Opt-in: check GitHub Releases once at launch (never polls).
    pub auto_update: bool,
    #[serde(default)]
    pub voicemeeter_mode: bool,
    #[serde(default)]
    pub auto_separate_apps_on_launch: bool,
    #[serde(default)]
    pub low_resource_mode: bool,
    #[serde(default)]
    pub wavelink_pro_mode: Option<bool>,
    #[serde(default)]
    pub voicemeeter_pro_mode: Option<bool>,
    #[serde(default)]
    pub potato_apps_display: PotatoAppsDisplay,
    pub potato_studio_dock: bool,
    #[serde(default)]
    pub potato_spectrum_style: SpectrumStyle,
    #[serde(default)]
    pub potato_spectrum_source: SpectrumSource,
    #[serde(default)]
    pub support_prompt: SupportPromptState,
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

    /// Resolves the mixer layout; a legacy `horizontal_mixer: true` file (no `mixer_layout`
    /// stored, so it reads back as the `Matrix` default) keeps its Horizontal strips.
    pub const fn effective_mixer_layout(&self) -> MixerLayout {
        match self.mixer_layout {
            MixerLayout::Matrix if self.horizontal_mixer => MixerLayout::Horizontal,
            layout => layout,
        }
    }

    /// Last Console orientation chosen (`Horizontal` if `console_horizontal`, else `Vertical`).
    pub const fn last_console_layout(&self) -> MixerLayout {
        if self.console_horizontal {
            MixerLayout::Horizontal
        } else {
            MixerLayout::Vertical
        }
    }

    /// Resolves workspace-scoped Pro mode so Potato's console state never bleeds into Wave Link.
    pub const fn effective_pro_mode(&self, voicemeeter_mode: bool) -> bool {
        if voicemeeter_mode {
            match self.voicemeeter_pro_mode {
                Some(v) => v,
                None => true,
            }
        } else {
            match self.wavelink_pro_mode {
                Some(v) => v,
                None => false,
            }
        }
    }

    /// Sets `mixer_layout` while keeping legacy `horizontal_mixer` and `console_horizontal` synced.
    pub fn set_mixer_layout(&mut self, layout: MixerLayout) {
        self.mixer_layout = layout;
        self.horizontal_mixer = layout == MixerLayout::Horizontal;
        match layout {
            MixerLayout::Vertical => self.console_horizontal = false,
            MixerLayout::Horizontal => self.console_horizontal = true,
            MixerLayout::Matrix => {}
        }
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
            accent_color: AccentColor::ThemeDefault,
            keybinds: default_keybinds(),
            pro_mode: false,
            mini_mode: false,
            horizontal_mixer: false,
            mixer_layout: MixerLayout::Matrix,
            console_horizontal: false,
            audiophile_mode: false,
            secondary_speakers_device_id: None,
            dual_output_mode: DualOutputMode::Primary,
            onboarding_completed: false,
            recordings_dir: None,
            vst_scan_paths: Vec::new(),
            sample_rate: 48_000,
            buffer_frames: 256,
            exclusive_mode: false,
            safe_buffer_mode: false,
            auto_update: false,
            voicemeeter_mode: false,
            auto_separate_apps_on_launch: false,
            low_resource_mode: false,
            wavelink_pro_mode: None,
            voicemeeter_pro_mode: None,
            potato_apps_display: PotatoAppsDisplay::InlineBay,
            potato_studio_dock: true,
            potato_spectrum_style: SpectrumStyle::Bars,
            potato_spectrum_source: SpectrumSource::Master,
            support_prompt: SupportPromptState::default(),
        }
    }
}

/// `%LOCALAPPDATA%\AudTato`, falling back to a relative `.audtato-data`
/// when the variable is unset or empty.
pub fn app_data_dir() -> PathBuf {
    match std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        Some(base) => PathBuf::from(base).join("AudTato"),
        None => PathBuf::from(".audtato-data"),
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
            AudTatoError::Storage(format!("invalid settings {}: {e}", path.display()))
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(UserSettings::default()),
        Err(e) => Err(AudTatoError::Storage(format!(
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
        AudTatoError::Storage(format!("{what} {}: {e}", path.display()))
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
        let empty: UserSettings = serde_json::from_str("{}").expect("empty json");
        assert!(!empty.voicemeeter_mode);
        assert!(!empty.auto_separate_apps_on_launch);
        assert!(!empty.low_resource_mode);
        assert_eq!(empty.wavelink_pro_mode, None);
        assert_eq!(empty.voicemeeter_pro_mode, None);
        assert!(empty.potato_studio_dock);
        assert_eq!(empty.potato_spectrum_style, SpectrumStyle::Bars);
        assert_eq!(empty.potato_spectrum_source, SpectrumSource::Master);

        let legacy: UserSettings =
            serde_json::from_str(r#"{"voicemeeter_mode": true}"#).expect("legacy json");
        assert!(legacy.voicemeeter_mode);
        assert!(!legacy.auto_separate_apps_on_launch);
        assert!(!legacy.low_resource_mode);
        assert!(!legacy.audiophile_mode);
        assert_eq!(legacy.secondary_speakers_device_id, None);
        assert_eq!(legacy.dual_output_mode, DualOutputMode::Primary);
        assert!(!legacy.horizontal_mixer);
        assert_eq!(legacy.effective_mixer_layout(), MixerLayout::Matrix);
        assert!(!legacy.minimize_to_tray);
        assert!(legacy.close_to_tray);
        assert!(!legacy.auto_update, "auto-update must stay opt-in");
        assert_eq!(legacy.effective_theme(), ThemeId::ObsidianPro);
        assert_eq!(legacy.keybinds, default_keybinds());

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        let custom = UserSettings {
            audiophile_mode: true,
            secondary_speakers_device_id: Some("dev-speakers".into()),
            dual_output_mode: DualOutputMode::Both,
            horizontal_mixer: true,
            voicemeeter_mode: true,
            auto_separate_apps_on_launch: true,
            low_resource_mode: true,
            wavelink_pro_mode: Some(false),
            voicemeeter_pro_mode: Some(true),
            potato_studio_dock: false,
            potato_spectrum_style: SpectrumStyle::Curve,
            potato_spectrum_source: SpectrumSource::Selected,
            ..UserSettings::default()
        };
        save_settings(&path, &custom).expect("save");
        let loaded = load_settings(&path).expect("load");
        assert_eq!(loaded.wavelink_pro_mode, Some(false));
        assert_eq!(loaded.voicemeeter_pro_mode, Some(true));
        assert!(!loaded.potato_studio_dock);
        assert_eq!(loaded.potato_spectrum_style, SpectrumStyle::Curve);
        assert_eq!(loaded.potato_spectrum_source, SpectrumSource::Selected);
        assert_eq!(loaded, custom);
    }

    #[test]
    fn mixer_layout_defaults_to_matrix_and_migrates_legacy_horizontal_flag() {
        assert_eq!(MixerLayout::default(), MixerLayout::Matrix);
        assert_eq!(
            UserSettings::default().effective_mixer_layout(),
            MixerLayout::Matrix
        );

        // Pre-0.1.5 files only carried `horizontal_mixer`.
        let legacy_h: UserSettings =
            serde_json::from_str(r#"{"horizontal_mixer": true}"#).expect("legacy horizontal");
        assert_eq!(legacy_h.effective_mixer_layout(), MixerLayout::Horizontal);
        let legacy_v: UserSettings =
            serde_json::from_str(r#"{"horizontal_mixer": false}"#).expect("legacy vertical");
        assert_eq!(legacy_v.effective_mixer_layout(), MixerLayout::Matrix);

        // Every explicit choice roundtrips and keeps the legacy flag in step.
        for layout in [
            MixerLayout::Matrix,
            MixerLayout::Vertical,
            MixerLayout::Horizontal,
        ] {
            let mut s = legacy_h.clone();
            s.set_mixer_layout(layout);
            assert_eq!(s.horizontal_mixer, layout == MixerLayout::Horizontal);
            let json = serde_json::to_string(&s).expect("encode");
            let back: UserSettings = serde_json::from_str(&json).expect("decode");
            assert_eq!(back.effective_mixer_layout(), layout, "{json}");
        }
        assert!(serde_json::to_string(&MixerLayout::Vertical)
            .expect("encode")
            .contains("vertical"));

        // Switching between Wave Link (Matrix) and Console preserves last Console orientation.
        let mut s = UserSettings::default();
        assert_eq!(s.last_console_layout(), MixerLayout::Vertical);
        s.set_mixer_layout(MixerLayout::Horizontal);
        assert_eq!(s.last_console_layout(), MixerLayout::Horizontal);
        s.set_mixer_layout(MixerLayout::Matrix);
        assert_eq!(s.effective_mixer_layout(), MixerLayout::Matrix);
        assert_eq!(s.last_console_layout(), MixerLayout::Horizontal);
        s.set_mixer_layout(MixerLayout::Vertical);
        assert_eq!(s.last_console_layout(), MixerLayout::Vertical);
        s.set_mixer_layout(MixerLayout::Matrix);
        assert_eq!(s.last_console_layout(), MixerLayout::Vertical);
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

        // Explicit `theme_id` wins over legacy `dark_theme` and roundtrips across all 17 variants.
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

    #[test]
    fn header_flip_pairs_dark_and_light_and_restores_last_dark_theme() {
        assert_eq!(
            ThemeId::Nord.appearance_flip(None),
            ThemeId::CatppuccinLatte
        );
        assert_eq!(
            ThemeId::WarmCarbon.appearance_flip(None),
            ThemeId::StudioLight
        );
        assert_eq!(
            ThemeId::CatppuccinLatte.appearance_flip(None),
            ThemeId::CatppuccinMocha
        );
        assert_eq!(
            ThemeId::StudioLight.appearance_flip(None),
            ThemeId::ObsidianPro
        );
        assert_eq!(
            ThemeId::CatppuccinLatte.appearance_flip(Some(ThemeId::Dracula)),
            ThemeId::Dracula
        );
        // A light "last dark" is ignored; every flip lands on the opposite appearance.
        for theme in ThemeId::ALL {
            let flipped = theme.appearance_flip(Some(ThemeId::StudioLight));
            assert_ne!(flipped.is_dark(), theme.is_dark(), "{theme:?}");
        }
    }

    #[test]
    fn seventeen_themes_split_into_two_light_and_fifteen_dark_across_three_groups() {
        let light: Vec<ThemeId> = ThemeId::ALL.into_iter().filter(|t| !t.is_dark()).collect();
        assert_eq!(light, vec![ThemeId::CatppuccinLatte, ThemeId::StudioLight]);
        assert_eq!(ThemeId::ALL.iter().filter(|t| t.is_dark()).count(), 15);
        assert_eq!(THEME_GROUPS[2].1[0], ThemeId::WaveCharcoal);
        assert_eq!(
            ThemeId::WaveCharcoal.appearance_flip(None),
            ThemeId::StudioLight
        );

        // Every theme appears in exactly one gallery group.
        let grouped: Vec<ThemeId> = THEME_GROUPS
            .iter()
            .flat_map(|(_, themes)| themes.iter().copied())
            .collect();
        assert_eq!(grouped.len(), ThemeId::ALL.len());
        for theme in ThemeId::ALL {
            assert_eq!(grouped.iter().filter(|t| **t == theme).count(), 1);
        }

        // Legacy & new snake_case names stay stable for settings.json files.
        let legacy: UserSettings =
            serde_json::from_str(r#"{"theme_id": "rosewood_studio"}"#).expect("legacy theme");
        assert_eq!(legacy.effective_theme(), ThemeId::RosewoodStudio);
        let charcoal: UserSettings =
            serde_json::from_str(r#"{"theme_id": "wave_charcoal"}"#).expect("wave charcoal");
        assert_eq!(charcoal.effective_theme(), ThemeId::WaveCharcoal);
        assert_eq!(ThemeId::WaveCharcoal.display_name(), "Wave Charcoal");
        let mocha: UserSettings =
            serde_json::from_str(r#"{"theme_id": "catppuccin_mocha"}"#).expect("mocha");
        assert_eq!(mocha.effective_theme(), ThemeId::CatppuccinMocha);
    }

    #[test]
    fn accent_colors_resolve_distinct_dark_and_light_hexes_and_roundtrip() {
        assert_eq!(AccentColor::ThemeDefault.resolve_hex(true), None);
        assert_eq!(AccentColor::ThemeDefault.resolve_hex(false), None);
        for accent in &AccentColor::ALL[1..] {
            let dark = accent.resolve_hex(true).expect("dark hex");
            let light = accent.resolve_hex(false).expect("light hex");
            assert_ne!(dark, light, "{accent:?} must differ on light themes");
            // Light variants are darker (lower summed RGB) for legibility on pale canvases.
            let lum = |c: u32| ((c >> 16) & 0xFF) + ((c >> 8) & 0xFF) + (c & 0xFF);
            assert!(
                lum(light) < lum(dark),
                "{accent:?} light variant must be darker"
            );
        }

        let legacy: UserSettings = serde_json::from_str("{}").expect("legacy");
        assert_eq!(legacy.accent_color, AccentColor::ThemeDefault);
        for accent in AccentColor::ALL {
            let s = UserSettings {
                accent_color: accent,
                ..UserSettings::default()
            };
            let json = serde_json::to_string(&s).expect("serialize accent");
            let decoded: UserSettings = serde_json::from_str(&json).expect("deserialize accent");
            assert_eq!(decoded.accent_color, accent);
            assert!(!accent.display_name().is_empty());
        }
    }

    #[test]
    fn potato_apps_display_and_workspace_pro_mode_stay_isolated() {
        let legacy: UserSettings = serde_json::from_str("{}").expect("legacy settings");
        assert_eq!(legacy.potato_apps_display, PotatoAppsDisplay::InlineBay);
        assert!(!legacy.effective_pro_mode(false));
        assert!(legacy.effective_pro_mode(true));

        let mut s = UserSettings {
            pro_mode: true,
            wavelink_pro_mode: Some(false),
            voicemeeter_pro_mode: Some(true),
            potato_apps_display: PotatoAppsDisplay::CompactPill,
            ..UserSettings::default()
        };
        assert!(!s.effective_pro_mode(false));
        assert!(s.effective_pro_mode(true));

        let json = serde_json::to_string(&s).expect("serialize");
        let decoded: UserSettings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded.potato_apps_display, PotatoAppsDisplay::CompactPill);
        assert!(!decoded.effective_pro_mode(false));
        assert!(decoded.effective_pro_mode(true));

        s.wavelink_pro_mode = None;
        assert!(!s.effective_pro_mode(false));
    }

    #[test]
    fn support_prompt_schedule_and_persistence_work_cleanly() {
        assert_eq!(GITHUB_SPONSORS_URL, "https://github.com/sponsors/Ry0x7");
        assert_eq!(KOFI_URL, "https://ko-fi.com/ry0x7");
        assert_eq!(SUPPORT_PROMPT_MIN_LAUNCHES, 3);
        assert_eq!(SUPPORT_PROMPT_LATER_SECS, 14 * 24 * 60 * 60);
        assert_eq!(SUPPORT_PROMPT_THANKED_SECS, 60 * 24 * 60 * 60);

        let legacy: UserSettings = serde_json::from_str("{}").expect("legacy settings");
        assert_eq!(legacy.support_prompt, SupportPromptState::default());

        let now = 1_700_000_000u64;
        let mut state = SupportPromptState::default();
        assert!(!state.should_show(now));

        state.record_launch();
        assert_eq!(state.launch_count, 1);
        assert!(!state.should_show(now));

        state.record_launch();
        assert_eq!(state.launch_count, 2);
        assert!(!state.should_show(now));

        state.record_launch();
        assert_eq!(state.launch_count, 3);
        assert!(state.should_show(now));

        state.apply_action(SupportPromptAction::Later, now);
        assert!(!state.should_show(now));
        assert!(!state.should_show(now + SUPPORT_PROMPT_LATER_SECS - 1));
        assert!(state.should_show(now + SUPPORT_PROMPT_LATER_SECS));

        state.apply_action(SupportPromptAction::Supported, now);
        assert!(!state.should_show(now + SUPPORT_PROMPT_LATER_SECS));
        assert!(!state.should_show(now + SUPPORT_PROMPT_THANKED_SECS - 1));
        assert!(state.should_show(now + SUPPORT_PROMPT_THANKED_SECS));

        state.apply_action(SupportPromptAction::Never, now);
        assert!(state.dismissed_forever);
        assert!(!state.should_show(now + SUPPORT_PROMPT_THANKED_SECS * 100));

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        let custom = UserSettings {
            support_prompt: SupportPromptState {
                launch_count: 5,
                snoozed_until_unix_secs: now + 999,
                dismissed_forever: false,
            },
            ..UserSettings::default()
        };
        save_settings(&path, &custom).expect("save");
        let loaded = load_settings(&path).expect("load");
        assert_eq!(loaded.support_prompt, custom.support_prompt);
    }
}
