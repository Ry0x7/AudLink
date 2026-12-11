//! Apple-Pro visual tokens (Dark / Light), persisted UI preferences, fader/meter/percent
//! taper math, plain-English formatters, and pure keyboard helpers.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use gpui::{point, px, rgb, rgba, BoxShadow, FontFeatures, Hsla};
use serde::{Deserialize, Serialize};

use crate::audio::app_discovery::display_name;
use crate::domain::models::{
    AudioDeviceInfo, AudioSource, ChannelKind, VoicePreset, MAX_GAIN_DB, MIN_GAIN_DB,
};
use crate::system::settings::{AccentColor, ThemeId};

// ---------------------------------------------------------------------------
// Appearance tokens
// ---------------------------------------------------------------------------

/// Raw `0xRRGGBB` (or `0xRRGGBBAA` for hairlines/scrim) design tokens for one appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tokens {
    pub canvas: u32,
    pub titlebar: u32,
    pub card: u32,
    pub elevated: u32,
    pub hover: u32,
    pub inset: u32,
    pub hairline_rgba: u32,
    pub subtle_rgba: u32,
    pub scrim_rgba: u32,
    pub ink: u32,
    pub ink2: u32,
    pub ink3: u32,
    pub blue: u32,
    pub mint: u32,
    pub amber: u32,
    pub red: u32,
}

pub const DARK_TOKENS: Tokens = Tokens {
    canvas: 0x0F1014,
    titlebar: 0x13151A,
    card: 0x181A20,
    elevated: 0x22252D,
    hover: 0x2B2F39,
    inset: 0x121419,
    hairline_rgba: 0xFFFFFF14, // rgba(255,255,255,0.08)
    subtle_rgba: 0xFFFFFF0D,   // rgba(255,255,255,0.05)
    scrim_rgba: 0x05070BC8,
    ink: 0xF5F6F8,
    ink2: 0x9BA1AE,
    ink3: 0x646B78,
    blue: 0x0A84FF,
    mint: 0x30D158,
    amber: 0xFF9F0A,
    red: 0xFF453A,
};

/// Studio Light, retuned soft & glare-free: dimmed canvas, ink-tinted hairlines, deep accents.
pub const LIGHT_TOKENS: Tokens = Tokens {
    canvas: 0xE3E6EC,
    titlebar: 0xD8DCE4,
    card: 0xF2F4F8,
    elevated: 0xD5DAE4,
    hover: 0xC8CFD9,
    inset: 0xDDE1E9,
    hairline_rgba: 0x1A202C2E,
    subtle_rgba: 0x1A202C18,
    scrim_rgba: 0x0E121B78,
    ink: 0x1A1D26,
    ink2: 0x444B5A,
    ink3: 0x636B7C,
    blue: 0x0066D6,
    mint: 0x1F8A4C,
    amber: 0xC27803,
    red: 0xD92D20,
};

pub const MIDNIGHT_SLATE_TOKENS: Tokens = Tokens {
    canvas: 0x0C111C,
    titlebar: 0x101726,
    card: 0x141D2F,
    elevated: 0x1D2940,
    hover: 0x263552,
    inset: 0x0A0F1A,
    hairline_rgba: 0xE2E8F016,
    subtle_rgba: 0xE2E8F00D,
    scrim_rgba: 0x040710CC,
    ink: 0xF1F5F9,
    ink2: 0x94A3B8,
    ink3: 0x64748B,
    blue: 0x3B82F6,
    mint: 0x38BDF8,
    amber: 0xFBBF24,
    red: 0xF87171,
};

pub const WARM_CARBON_TOKENS: Tokens = Tokens {
    canvas: 0x141210,
    titlebar: 0x191613,
    card: 0x1F1C18,
    elevated: 0x2A2621,
    hover: 0x35302A,
    inset: 0x100E0C,
    hairline_rgba: 0xFFF7ED16,
    subtle_rgba: 0xFFF7ED0D,
    scrim_rgba: 0x090705CC,
    ink: 0xFAF6F0,
    ink2: 0xAEA69B,
    ink3: 0x7A7268,
    blue: 0xF59E0B,
    mint: 0x34D399,
    amber: 0xFB923C,
    red: 0xEF4444,
};

pub const EMERALD_CONSOLE_TOKENS: Tokens = Tokens {
    canvas: 0x0B1411,
    titlebar: 0x0F1B17,
    card: 0x13221D,
    elevated: 0x1B2F28,
    hover: 0x243D34,
    inset: 0x09110E,
    hairline_rgba: 0xECFDF516,
    subtle_rgba: 0xECFDF50D,
    scrim_rgba: 0x040A08CC,
    ink: 0xECFDF5,
    ink2: 0x9BB8AE,
    ink3: 0x628076,
    blue: 0x10B981,
    mint: 0x34D399,
    amber: 0xF59E0B,
    red: 0xF87171,
};

pub const ROSEWOOD_STUDIO_TOKENS: Tokens = Tokens {
    canvas: 0x150F16,
    titlebar: 0x1B131C,
    card: 0x221824,
    elevated: 0x2E2131,
    hover: 0x3A2A3E,
    inset: 0x110C12,
    hairline_rgba: 0xFDF2F816,
    subtle_rgba: 0xFDF2F80D,
    scrim_rgba: 0x09050ACC,
    ink: 0xFAF5F9,
    ink2: 0xB8A3B5,
    ink3: 0x7F6B7C,
    blue: 0xF43F5E,
    mint: 0x34D399,
    amber: 0xFBBF24,
    red: 0xFB7185,
};

/// Catppuccin Mocha (official flavor hexes).
pub const CATPPUCCIN_MOCHA_TOKENS: Tokens = Tokens {
    canvas: 0x181825,
    titlebar: 0x11111B,
    card: 0x1E1E2E,
    elevated: 0x313244,
    hover: 0x45475A,
    inset: 0x181825,
    hairline_rgba: 0xCDD6F416,
    subtle_rgba: 0xCDD6F40D,
    scrim_rgba: 0x11111BCC,
    ink: 0xCDD6F4,
    ink2: 0xA6ADC8,
    ink3: 0x7F849C,
    blue: 0xCBA6F7,
    mint: 0xA6E3A1,
    amber: 0xF9E2AF,
    red: 0xF38BA8,
};

/// Catppuccin Macchiato.
pub const CATPPUCCIN_MACCHIATO_TOKENS: Tokens = Tokens {
    canvas: 0x1E2030,
    titlebar: 0x181926,
    card: 0x24273A,
    elevated: 0x363A4F,
    hover: 0x494D64,
    inset: 0x1E2030,
    hairline_rgba: 0xCAD3F516,
    subtle_rgba: 0xCAD3F50D,
    scrim_rgba: 0x181926CC,
    ink: 0xCAD3F5,
    ink2: 0xA5ADCB,
    ink3: 0x8087A2,
    blue: 0xC6A0F6,
    mint: 0xA6DA95,
    amber: 0xEED49F,
    red: 0xED8796,
};

/// Catppuccin Frappé.
pub const CATPPUCCIN_FRAPPE_TOKENS: Tokens = Tokens {
    canvas: 0x292C3C,
    titlebar: 0x232634,
    card: 0x303446,
    elevated: 0x414559,
    hover: 0x51576D,
    inset: 0x292C3C,
    hairline_rgba: 0xC6D0F516,
    subtle_rgba: 0xC6D0F50D,
    scrim_rgba: 0x232634CC,
    ink: 0xC6D0F5,
    ink2: 0xA5ADCE,
    ink3: 0x838BA7,
    blue: 0xCA9EE6,
    mint: 0xA6D189,
    amber: 0xE5C890,
    red: 0xE78284,
};

/// Catppuccin Latte, softened: dimmed canvas so the light theme never glares.
pub const CATPPUCCIN_LATTE_TOKENS: Tokens = Tokens {
    canvas: 0xDCE0E8,
    titlebar: 0xD2D7E2,
    card: 0xEFF1F5,
    elevated: 0xCCD0DA,
    hover: 0xBCC0CC,
    inset: 0xE6E9EF,
    hairline_rgba: 0x4C4F692E,
    subtle_rgba: 0x4C4F691A,
    scrim_rgba: 0x0E121B78,
    ink: 0x2B2E42,
    ink2: 0x4C4F69,
    ink3: 0x6C6F85,
    blue: 0x8839EF,
    mint: 0x40A02B,
    amber: 0xDF8E1D,
    red: 0xD20F39,
};

/// Tokyo Night.
pub const TOKYO_NIGHT_TOKENS: Tokens = Tokens {
    canvas: 0x16161E,
    titlebar: 0x1A1B26,
    card: 0x1F2335,
    elevated: 0x292E42,
    hover: 0x3B4261,
    inset: 0x13141C,
    hairline_rgba: 0xC0CAF516,
    subtle_rgba: 0xC0CAF50D,
    scrim_rgba: 0x0C0C12CC,
    ink: 0xC0CAF5,
    ink2: 0xA9B1D6,
    ink3: 0x737AA2,
    blue: 0x7AA2F7,
    mint: 0x9ECE6A,
    amber: 0xE0AF68,
    red: 0xF7768E,
};

/// Nord.
pub const NORD_TOKENS: Tokens = Tokens {
    canvas: 0x242933,
    titlebar: 0x2E3440,
    card: 0x3B4252,
    elevated: 0x434C5E,
    hover: 0x4C566A,
    inset: 0x20242D,
    hairline_rgba: 0xECEFF416,
    subtle_rgba: 0xECEFF40D,
    scrim_rgba: 0x1A1E25CC,
    ink: 0xECEFF4,
    ink2: 0xAEB7C6,
    ink3: 0x7B88A1,
    blue: 0x88C0D0,
    mint: 0xA3BE8C,
    amber: 0xEBCB8B,
    red: 0xBF616A,
};

/// Dracula.
pub const DRACULA_TOKENS: Tokens = Tokens {
    canvas: 0x1E1F29,
    titlebar: 0x21222C,
    card: 0x282A36,
    elevated: 0x343746,
    hover: 0x44475A,
    inset: 0x191A21,
    hairline_rgba: 0xF8F8F216,
    subtle_rgba: 0xF8F8F20D,
    scrim_rgba: 0x0E0F14CC,
    ink: 0xF8F8F2,
    ink2: 0xC0C2D4,
    ink3: 0x7D88B5,
    blue: 0xBD93F9,
    mint: 0x50FA7B,
    amber: 0xFFB86C,
    red: 0xFF5555,
};

/// Gruvbox Dark.
pub const GRUVBOX_DARK_TOKENS: Tokens = Tokens {
    canvas: 0x1D2021,
    titlebar: 0x282828,
    card: 0x32302F,
    elevated: 0x3C3836,
    hover: 0x504945,
    inset: 0x181A1B,
    hairline_rgba: 0xEBDBB216,
    subtle_rgba: 0xEBDBB20D,
    scrim_rgba: 0x0D0E0ECC,
    ink: 0xEBDBB2,
    ink2: 0xBDAE93,
    ink3: 0x928374,
    blue: 0xFE8019,
    mint: 0xB8BB26,
    amber: 0xFABD2F,
    red: 0xFB4934,
};

/// Rosé Pine.
pub const ROSE_PINE_TOKENS: Tokens = Tokens {
    canvas: 0x16141F,
    titlebar: 0x191724,
    card: 0x1F1D2E,
    elevated: 0x26233A,
    hover: 0x403D52,
    inset: 0x131119,
    hairline_rgba: 0xE0DEF416,
    subtle_rgba: 0xE0DEF40D,
    scrim_rgba: 0x0B0A10CC,
    ink: 0xE0DEF4,
    ink2: 0x908CAA,
    ink3: 0x6E6A86,
    blue: 0xEBBCBA,
    mint: 0x9CCFD8,
    amber: 0xF6C177,
    red: 0xEB6F92,
};

/// Everforest Dark.
pub const EVERFOREST_DARK_TOKENS: Tokens = Tokens {
    canvas: 0x232A2E,
    titlebar: 0x272E33,
    card: 0x2D353B,
    elevated: 0x343F44,
    hover: 0x3D484D,
    inset: 0x1E2326,
    hairline_rgba: 0xD3C6AA16,
    subtle_rgba: 0xD3C6AA0D,
    scrim_rgba: 0x101416CC,
    ink: 0xD3C6AA,
    ink2: 0x9DA9A0,
    ink3: 0x7A8478,
    blue: 0xA7C080,
    mint: 0x83C092,
    amber: 0xDBBC7F,
    red: 0xE67E80,
};

/// Returns the static color token set for any of the 16 curated themes.
pub const fn tokens_for_theme(theme: ThemeId) -> &'static Tokens {
    match theme {
        ThemeId::ObsidianPro => &DARK_TOKENS,
        ThemeId::StudioLight => &LIGHT_TOKENS,
        ThemeId::MidnightSlate => &MIDNIGHT_SLATE_TOKENS,
        ThemeId::WarmCarbon => &WARM_CARBON_TOKENS,
        ThemeId::EmeraldConsole => &EMERALD_CONSOLE_TOKENS,
        ThemeId::RosewoodStudio => &ROSEWOOD_STUDIO_TOKENS,
        ThemeId::CatppuccinMocha => &CATPPUCCIN_MOCHA_TOKENS,
        ThemeId::CatppuccinMacchiato => &CATPPUCCIN_MACCHIATO_TOKENS,
        ThemeId::CatppuccinFrappe => &CATPPUCCIN_FRAPPE_TOKENS,
        ThemeId::CatppuccinLatte => &CATPPUCCIN_LATTE_TOKENS,
        ThemeId::TokyoNight => &TOKYO_NIGHT_TOKENS,
        ThemeId::Nord => &NORD_TOKENS,
        ThemeId::Dracula => &DRACULA_TOKENS,
        ThemeId::GruvboxDark => &GRUVBOX_DARK_TOKENS,
        ThemeId::RosePine => &ROSE_PINE_TOKENS,
        ThemeId::EverforestDark => &EVERFOREST_DARK_TOKENS,
    }
}

/// Resolved GPUI colors for the active appearance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub canvas: Hsla,
    pub titlebar: Hsla,
    pub card: Hsla,
    pub elevated: Hsla,
    pub hover: Hsla,
    pub inset: Hsla,
    pub hairline: Hsla,
    pub subtle: Hsla,
    pub scrim: Hsla,
    pub ink: Hsla,
    pub ink2: Hsla,
    pub ink3: Hsla,
    pub blue: Hsla,
    pub mint: Hsla,
    pub amber: Hsla,
    pub red: Hsla,
    /// Crisp white used for slider thumbs and switch knobs; text on accents uses [`ink_on`].
    pub white: Hsla,
    /// `true` for dark canvases; drives modal shadows, rims, and the brand mark.
    pub is_dark: bool,
}

impl Palette {
    pub fn for_theme(theme: ThemeId) -> Self {
        Self::for_theme_and_accent(theme, AccentColor::ThemeDefault)
    }

    /// Theme surfaces with the user's accent override applied to `blue` (the accent slot).
    pub fn for_theme_and_accent(theme: ThemeId, accent: AccentColor) -> Self {
        let mut pal = Self::from_tokens(tokens_for_theme(theme));
        if let Some(hex) = accent.resolve_hex(theme.is_dark()) {
            pal.blue = rgb(hex).into();
        }
        pal
    }

    pub fn from_tokens(t: &Tokens) -> Self {
        Self {
            canvas: rgb(t.canvas).into(),
            titlebar: rgb(t.titlebar).into(),
            card: rgb(t.card).into(),
            elevated: rgb(t.elevated).into(),
            hover: rgb(t.hover).into(),
            inset: rgb(t.inset).into(),
            hairline: rgba(t.hairline_rgba).into(),
            subtle: rgba(t.subtle_rgba).into(),
            scrim: rgba(t.scrim_rgba).into(),
            ink: rgb(t.ink).into(),
            ink2: rgb(t.ink2).into(),
            ink3: rgb(t.ink3).into(),
            blue: rgb(t.blue).into(),
            mint: rgb(t.mint).into(),
            amber: rgb(t.amber).into(),
            red: rgb(t.red).into(),
            white: rgb(0xFFFFFF).into(),
            is_dark: hex_brightness(t.canvas) < 128,
        }
    }
}

/// YIQ perceived brightness (`0..=255`) of a `0xRRGGBB` color.
const fn hex_brightness(hex: u32) -> u32 {
    (((hex >> 16) & 0xFF) * 299 + ((hex >> 8) & 0xFF) * 587 + (hex & 0xFF) * 114) / 1000
}

/// Legible text/icon color on a solid `bg` fill: near-black on pastel accents
/// (Catppuccin mauve, Nord frost, Rosé Pine rose), white on deep ones.
pub fn ink_on(bg: Hsla) -> Hsla {
    let c = bg.to_rgb();
    let brightness = c.r * 0.299 + c.g * 0.587 + c.b * 0.114;
    if brightness >= 150.0 / 255.0 {
        rgb(0x11111B).into()
    } else {
        rgb(0xFFFFFF).into()
    }
}

/// Returns `color` with its alpha replaced by `alpha` (`0.0..=1.0`).
#[inline]
pub fn alpha(color: Hsla, alpha: f32) -> Hsla {
    Hsla {
        a: alpha.clamp(0.0, 1.0),
        ..color
    }
}

/// Fully opaque copy of `color` (overlay surfaces must never show content through).
#[inline]
pub fn opaque(color: Hsla) -> Hsla {
    alpha(color, 1.0)
}

/// Deep layered Apple-Pro elevation shadow for modals, sheets, and popovers.
pub fn modal_shadows(dark: bool) -> Vec<BoxShadow> {
    if dark {
        vec![
            BoxShadow {
                color: rgba(0x000000B0).into(),
                offset: point(px(0.0), px(24.0)),
                blur_radius: px(48.0),
                spread_radius: px(-10.0),
                inset: false,
            },
            BoxShadow {
                color: rgba(0x00000066).into(),
                offset: point(px(0.0), px(6.0)),
                blur_radius: px(16.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    } else {
        vec![
            BoxShadow {
                color: rgba(0x0F172A38).into(),
                offset: point(px(0.0), px(20.0)),
                blur_radius: px(40.0),
                spread_radius: px(-8.0),
                inset: false,
            },
            BoxShadow {
                color: rgba(0x0F172A1C).into(),
                offset: point(px(0.0), px(4.0)),
                blur_radius: px(12.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }
}

/// Crisp 1px top specular rim for frosted-depth modal and popover surfaces.
pub fn specular_top_rim(dark: bool) -> Hsla {
    if dark {
        rgba(0xFFFFFF26).into()
    } else {
        rgba(0xFFFFFFC8).into()
    }
}

// Geometry.
pub const RADIUS_CARD: f32 = 12.0;
pub const RADIUS_CONTROL: f32 = 8.0;
pub const RADIUS_PILL: f32 = 999.0;
pub const TITLEBAR_HEIGHT_PX: f32 = 52.0;
pub const SIDEBAR_WIDTH_PX: f32 = 196.0;
pub const SIDEBAR_COLLAPSED_PX: f32 = 56.0;
pub const CARD_WIDTH_SIMPLE_PX: f32 = 224.0;
pub const CARD_WIDTH_PRO_PX: f32 = 248.0;
pub const FULL_WINDOW_WIDTH_PX: f32 = 1280.0;
pub const FULL_WINDOW_HEIGHT_PX: f32 = 780.0;
pub const MINI_WINDOW_WIDTH_PX: f32 = 400.0;
pub const MINI_WINDOW_HEIGHT_PX: f32 = 560.0;

/// Primary navigation destinations in the Apple Sequoia sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NavPage {
    #[default]
    Mixer,
    Soundboard,
    Recorder,
    Effects,
    Routing,
    Settings,
}

impl NavPage {
    pub const ALL: [Self; 6] = [
        Self::Mixer,
        Self::Soundboard,
        Self::Recorder,
        Self::Effects,
        Self::Routing,
        Self::Settings,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mixer => "Mixer",
            Self::Soundboard => "Soundboard",
            Self::Recorder => "Recorder",
            Self::Effects => "Effects & Plugins",
            Self::Routing => "Routing",
            Self::Settings => "Settings",
        }
    }
}

/// Shared OpenType `tnum` feature list for live dB, Hz, byte-size, and timer readouts.
pub fn tabular_nums() -> FontFeatures {
    static TNUM: LazyLock<FontFeatures> =
        LazyLock::new(|| FontFeatures(Arc::new(vec![("tnum".to_owned(), 1)])));
    TNUM.clone()
}

/// Parses `#RRGGBB` into a GPUI `Hsla`, falling back to `fallback` on malformed strings.
pub fn parse_hex_color(hex: &str, fallback: Hsla) -> Hsla {
    let raw = hex.trim().strip_prefix('#').unwrap_or(hex.trim());
    if raw.len() == 6 {
        if let Ok(val) = u32::from_str_radix(raw, 16) {
            return rgb(val).into();
        }
    }
    fallback
}

// Meter range in dBFS.
pub const METER_MIN_DB: f32 = -60.0;
pub const METER_MAX_DB: f32 = 0.0;

// ---------------------------------------------------------------------------
// Persisted UI preferences
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    Dark,
    Light,
}

impl Appearance {
    pub const fn tokens(self) -> &'static Tokens {
        match self {
            Self::Dark => &DARK_TOKENS,
            Self::Light => &LIGHT_TOKENS,
        }
    }

    pub fn palette(self) -> Palette {
        Palette::from_tokens(self.tokens())
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

/// `Simple` = Wave Link everyday view; `Pro` = Voicemeeter Banana buses, Tone Pad, recorder sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UiMode {
    #[default]
    Simple,
    Pro,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    pub appearance: Appearance,
    pub ui_mode: UiMode,
}

impl UiPrefs {
    /// Best-effort load: missing or corrupt files fall back to defaults.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    /// Atomic write-rename save; callers treat errors as non-fatal.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)
    }
}

pub fn prefs_path() -> PathBuf {
    crate::system::settings::app_data_dir().join("ui-prefs.json")
}

// ---------------------------------------------------------------------------
// Fader taper & numeric helpers
// ---------------------------------------------------------------------------

/// `(dB, travel)` knots: silence at 0, `-48 dB` at 15%, unity at 80%, `+12 dB` at 100%.
const TAPER: [(f32, f32); 4] = [
    (MIN_GAIN_DB, 0.0),
    (-48.0, 0.15),
    (0.0, 0.80),
    (MAX_GAIN_DB, 1.0),
];

/// Maps gain in `[-96, +12] dB` to normalized fader travel `[0.0, 1.0]` (unity = `0.80`).
pub fn gain_db_to_ratio(db: f32) -> f32 {
    if !db.is_finite() || db <= MIN_GAIN_DB {
        return 0.0;
    }
    let db = db.min(MAX_GAIN_DB);
    TAPER
        .windows(2)
        .find(|w| db <= w[1].0)
        .map(|w| {
            let ((d0, r0), (d1, r1)) = (w[0], w[1]);
            r0 + (db - d0) / (d1 - d0) * (r1 - r0)
        })
        .unwrap_or(1.0)
}

/// Inverse of [`gain_db_to_ratio`], snapped to `0.1 dB`; non-finite input fails safe to silence.
pub fn ratio_to_gain_db(ratio: f32) -> f32 {
    if !ratio.is_finite() || ratio <= 0.0 {
        return MIN_GAIN_DB;
    }
    let r = ratio.min(1.0);
    let raw = TAPER
        .windows(2)
        .find(|w| r <= w[1].1)
        .map(|w| {
            let ((d0, r0), (d1, r1)) = (w[0], w[1]);
            d0 + (r - r0) / (r1 - r0) * (d1 - d0)
        })
        .unwrap_or(MAX_GAIN_DB);
    ((raw * 10.0).round() / 10.0).clamp(MIN_GAIN_DB, MAX_GAIN_DB)
}

/// Friendly Simple-mode volume: `-96 dB` = 0%, `0 dB` = 80%, `+12 dB` = 100%.
pub fn gain_db_to_percent(db: f32) -> u8 {
    (gain_db_to_ratio(db) * 100.0).round() as u8
}

pub fn format_percent(db: f32) -> String {
    format!("{}%", gain_db_to_percent(db))
}

/// Linear map of `value` in `[min, max]` to `[0, 1]`.
pub fn range_to_ratio(value: f32, min: f32, max: f32) -> f32 {
    if !value.is_finite() || max <= min {
        return 0.0;
    }
    ((value - min) / (max - min)).clamp(0.0, 1.0)
}

/// Linear map of `ratio` in `[0, 1]` back to `[min, max]`, snapped to `step`.
pub fn ratio_to_range(ratio: f32, min: f32, max: f32, step: f32) -> f32 {
    let r = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let raw = min + r * (max - min);
    let snapped = if step > 0.0 {
        (raw / step).round() * step
    } else {
        raw
    };
    snapped.clamp(min, max)
}

/// Logarithmic frequency map (`20 Hz .. 20 kHz` feels even across the slider).
pub fn hz_to_ratio(hz: f32, min: f32, max: f32) -> f32 {
    if !hz.is_finite() || min <= 0.0 || max <= min {
        return 0.0;
    }
    ((hz.max(min).ln() - min.ln()) / (max.ln() - min.ln())).clamp(0.0, 1.0)
}

pub fn ratio_to_hz(ratio: f32, min: f32, max: f32) -> f32 {
    let r = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (min.ln() + r * (max.ln() - min.ln()))
        .exp()
        .round()
        .clamp(min, max)
}

/// Maps a click inside a `w × h` Tone/Pan pad to `(x, y)` in `[-1, 1]` (`y = +1` at the top).
pub fn pad_point_to_xy(rel_x: f32, rel_y: f32, w: f32, h: f32) -> (f32, f32) {
    if !(w > 1.0 && h > 1.0) || !rel_x.is_finite() || !rel_y.is_finite() {
        return (0.0, 0.0);
    }
    let snap = |v: f32| ((v * 100.0).round() / 100.0).clamp(-1.0, 1.0);
    (snap((rel_x / w) * 2.0 - 1.0), snap(1.0 - (rel_y / h) * 2.0))
}

/// Maps a meter level in dBFS (`[-60.0, 0.0]`) to a normalized bar fill `[0.0, 1.0]`.
pub fn meter_db_to_height_pct(db: f32) -> f32 {
    if !db.is_finite() || db <= METER_MIN_DB {
        return 0.0;
    }
    ((db - METER_MIN_DB) / (METER_MAX_DB - METER_MIN_DB)).clamp(0.0, 1.0)
}

/// Pro readout: `-inf dB`, `0.0 dB`, `+3.0 dB`, `-6.0 dB`.
pub fn format_db(db: f32) -> String {
    if !db.is_finite() || db <= MIN_GAIN_DB + 0.05 {
        "-inf dB".to_owned()
    } else if db.abs() < 0.05 {
        "0.0 dB".to_owned()
    } else if db > 0.0 {
        format!("+{db:.1} dB")
    } else {
        format!("{db:.1} dB")
    }
}

/// `80 Hz`, `2.5 kHz`.
pub fn format_hz(hz: f32) -> String {
    if hz >= 1_000.0 {
        format!("{:.1} kHz", hz / 1_000.0)
    } else {
        format!("{hz:.0} Hz")
    }
}

/// `4.0:1`.
pub fn format_ratio(ratio: f32) -> String {
    format!("{ratio:.1}:1")
}

/// Recorder timer: `00:14`, `12:03`, `1:02:03`.
pub fn format_duration_ms(ms: u64) -> String {
    let total = ms / 1_000;
    let (h, m, s) = (total / 3_600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Plain-English channel kind names (no jargon in Simple mode).
pub const fn channel_kind_label(kind: ChannelKind) -> &'static str {
    match kind {
        ChannelKind::System => "System",
        ChannelKind::Game => "Game",
        ChannelKind::Music => "Music",
        ChannelKind::VoiceChat => "Voice Chat",
        ChannelKind::Browser => "Browser",
        ChannelKind::Sfx => "Sound Effects",
        ChannelKind::Mic => "Microphone",
        ChannelKind::Aux => "Aux",
        ChannelKind::Custom => "Custom",
    }
}

/// Kinds offered in the `+ Add` popover, in display order.
pub const ADDABLE_KINDS: [ChannelKind; 9] = [
    ChannelKind::Mic,
    ChannelKind::Game,
    ChannelKind::Music,
    ChannelKind::VoiceChat,
    ChannelKind::Browser,
    ChannelKind::System,
    ChannelKind::Sfx,
    ChannelKind::Aux,
    ChannelKind::Custom,
];

/// Human-readable file size (`142 KB`, `3.4 MB`).
pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1_024 {
        format!("{} KB", (bytes + 512) / 1_024)
    } else {
        format!("{bytes} B")
    }
}

/// Plain-English summary of a channel's live `AudioSource`.
pub fn source_display_name(source: &AudioSource, devices: &[AudioDeviceInfo]) -> String {
    match source {
        AudioSource::None => "No source".to_owned(),
        AudioSource::DefaultInput => "Default Microphone".to_owned(),
        AudioSource::DefaultSystemLoopback => "System Audio".to_owned(),
        AudioSource::InputDevice { device_id } => {
            device_display_name(Some(device_id), devices, "Default Microphone")
        }
        AudioSource::LoopbackDevice { device_id } => {
            let name = device_display_name(Some(device_id), devices, "System Audio");
            format!("{name} (Loopback)")
        }
        AudioSource::Application { process_name, .. } => display_name(process_name),
    }
}

/// One-click voice presets shown in the FX sheet and the setup wizard.
pub const VOICE_PRESETS: [(VoicePreset, &str); 5] = [
    (VoicePreset::Natural, "Natural"),
    (VoicePreset::Broadcast, "Broadcast"),
    (VoicePreset::PodcastWarm, "Podcast Warm"),
    (VoicePreset::CrispClear, "Crisp Clear"),
    (VoicePreset::QuietRoom, "Quiet Room"),
];

/// Returns `base`, or `base 2`, `base 3`, … — the first name not already taken.
pub fn unique_name<'a>(base: &str, taken: impl Iterator<Item = &'a str> + Clone) -> String {
    if !taken.clone().any(|n| n.eq_ignore_ascii_case(base)) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|cand| !taken.clone().any(|n| n.eq_ignore_ascii_case(cand)))
        .unwrap_or_else(|| base.to_owned())
}

/// Resolves a human-readable device name from an optional device ID.
pub fn device_display_name(
    device_id: Option<&str>,
    devices: &[AudioDeviceInfo],
    fallback: &str,
) -> String {
    match device_id {
        None => fallback.to_owned(),
        Some(id) => devices
            .iter()
            .find(|d| d.id == id)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| "Disconnected device".to_owned()),
    }
}

// ---------------------------------------------------------------------------
// Keyboard shortcuts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShortcutAction {
    ToggleAudition,
    ToggleSelectedMonitorMute,
    ToggleSelectedStreamMute,
    ToggleSelectedSolo,
    ToggleSelectedLink,
    ToggleSelectedDspBypass,
    AdjustSelectedMonitorGain(f32),
    SelectAdjacentChannel(isize),
    ToggleHelp,
    Dismiss,
}

/// Pure keystroke-to-action mapper for deterministic shortcut handling and unit testing.
pub fn map_keystroke_to_action(key: &str, shift: bool) -> Option<ShortcutAction> {
    match key.to_ascii_lowercase().as_str() {
        "space" | " " => Some(ShortcutAction::ToggleAudition),
        "m" if shift => Some(ShortcutAction::ToggleSelectedStreamMute),
        "m" => Some(ShortcutAction::ToggleSelectedMonitorMute),
        "s" => Some(ShortcutAction::ToggleSelectedSolo),
        "l" => Some(ShortcutAction::ToggleSelectedLink),
        "b" => Some(ShortcutAction::ToggleSelectedDspBypass),
        "up" => Some(ShortcutAction::AdjustSelectedMonitorGain(1.5)),
        "down" => Some(ShortcutAction::AdjustSelectedMonitorGain(-1.5)),
        "left" => Some(ShortcutAction::SelectAdjacentChannel(-1)),
        "right" => Some(ShortcutAction::SelectAdjacentChannel(1)),
        "f1" => Some(ShortcutAction::ToggleHelp),
        "escape" => Some(ShortcutAction::Dismiss),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::AudioDirection;

    #[test]
    fn taper_puts_unity_at_eighty_percent_and_round_trips() {
        assert_eq!(gain_db_to_percent(MIN_GAIN_DB), 0);
        assert_eq!(gain_db_to_percent(0.0), 80);
        assert_eq!(gain_db_to_percent(MAX_GAIN_DB), 100);
        assert_eq!(gain_db_to_percent(f32::NAN), 0);
        assert_eq!(format_percent(0.0), "80%");
        assert!((gain_db_to_ratio(-48.0) - 0.15).abs() < 1e-6);

        for db in [-96.0_f32, -60.0, -48.0, -24.0, -6.0, 0.0, 6.0, 12.0] {
            let recovered = ratio_to_gain_db(gain_db_to_ratio(db));
            assert!((recovered - db).abs() <= 0.1, "db={db} -> {recovered}");
        }
        assert_eq!(ratio_to_gain_db(0.80), 0.0);
        assert_eq!(ratio_to_gain_db(-0.5), MIN_GAIN_DB);
        assert_eq!(ratio_to_gain_db(1.5), MAX_GAIN_DB);
        assert_eq!(ratio_to_gain_db(f32::NAN), MIN_GAIN_DB);
        assert_eq!(ratio_to_gain_db(f32::INFINITY), MIN_GAIN_DB);
        // Monotonic across the whole travel.
        let mut prev = -1.0;
        for step in 0..=100 {
            let r = gain_db_to_ratio(ratio_to_gain_db(step as f32 / 100.0));
            assert!(r >= prev);
            prev = r;
        }
    }

    #[test]
    fn range_log_and_pad_maps_clamp_safely() {
        assert_eq!(range_to_ratio(-24.0, -24.0, 24.0), 0.0);
        assert!((range_to_ratio(0.0, -24.0, 24.0) - 0.5).abs() < 1e-6);
        assert_eq!(ratio_to_range(0.5, -24.0, 24.0, 0.5), 0.0);
        assert_eq!(ratio_to_range(f32::NAN, 20.0, 500.0, 1.0), 20.0);
        assert_eq!(ratio_to_hz(0.0, 20.0, 20_000.0), 20.0);
        assert_eq!(ratio_to_hz(1.0, 20.0, 20_000.0), 20_000.0);
        assert!((hz_to_ratio(632.0, 20.0, 20_000.0) - 0.5).abs() < 0.01);
        assert_eq!(pad_point_to_xy(0.0, 0.0, 180.0, 180.0), (-1.0, 1.0));
        assert_eq!(pad_point_to_xy(90.0, 90.0, 180.0, 180.0), (0.0, 0.0));
        assert_eq!(pad_point_to_xy(400.0, 400.0, 180.0, 180.0), (1.0, -1.0));
        assert_eq!(pad_point_to_xy(10.0, 10.0, 0.0, 0.0), (0.0, 0.0));
    }

    #[test]
    fn meter_and_readout_formatters() {
        assert_eq!(meter_db_to_height_pct(-96.0), 0.0);
        assert!((meter_db_to_height_pct(-30.0) - 0.5).abs() < 1e-6);
        assert_eq!(meter_db_to_height_pct(6.0), 1.0);
        assert_eq!(meter_db_to_height_pct(f32::NAN), 0.0);
        assert_eq!(format_db(-96.0), "-inf dB");
        assert_eq!(format_db(-0.01), "0.0 dB");
        assert_eq!(format_db(-6.0), "-6.0 dB");
        assert_eq!(format_db(3.5), "+3.5 dB");
        assert_eq!(format_hz(80.0), "80 Hz");
        assert_eq!(format_hz(2_500.0), "2.5 kHz");
        assert_eq!(format_ratio(4.0), "4.0:1");
        assert_eq!(format_duration_ms(0), "00:00");
        assert_eq!(format_duration_ms(14_900), "00:14");
        assert_eq!(format_duration_ms(723_000), "12:03");
        assert_eq!(format_duration_ms(3_723_000), "1:02:03");
    }

    #[test]
    fn apple_palettes_use_system_accents_and_opaque_surfaces() {
        assert_eq!(Appearance::Dark.tokens().canvas, 0x0F1014);
        assert_eq!(Appearance::Dark.tokens().blue, 0x0A84FF);
        assert_eq!(Appearance::Dark.tokens().red, 0xFF453A);
        assert_eq!(Appearance::Light.tokens().canvas, 0xE3E6EC);
        assert_eq!(Appearance::Light.tokens().blue, 0x0066D6);
        assert_eq!(Appearance::Light.tokens().mint, 0x1F8A4C);
        assert_eq!(Appearance::Dark.toggled(), Appearance::Light);

        let dark = Appearance::Dark.palette();
        assert_eq!(dark.card.a, 1.0);
        assert!((dark.hairline.a - 0.08).abs() < 0.005);
        assert!((dark.subtle.a - 0.05).abs() < 0.005);
        assert_eq!(opaque(alpha(dark.card, 0.3)).a, 1.0);
        assert!((Appearance::Light.palette().hairline.a - 0.18).abs() < 0.005);

        // All 16 curated themes have distinct canvases, opaque surfaces, and a matching is_dark.
        let canvases: Vec<u32> = ThemeId::ALL
            .into_iter()
            .map(|id| {
                let pal = Palette::for_theme(id);
                assert_eq!(pal.is_dark, id.is_dark(), "{id:?}");
                assert_eq!(pal.canvas.a, 1.0);
                assert_eq!(pal.card.a, 1.0);
                tokens_for_theme(id).canvas
            })
            .collect();
        let unique: std::collections::HashSet<u32> = canvases.iter().copied().collect();
        assert_eq!(unique.len(), ThemeId::ALL.len());
    }

    #[test]
    fn catppuccin_flavors_and_accent_overrides_resolve_exact_hexes() {
        let mocha = tokens_for_theme(ThemeId::CatppuccinMocha);
        assert_eq!(
            (mocha.card, mocha.ink, mocha.blue),
            (0x1E1E2E, 0xCDD6F4, 0xCBA6F7)
        );
        let latte = tokens_for_theme(ThemeId::CatppuccinLatte);
        assert_eq!(
            (latte.canvas, latte.card, latte.blue),
            (0xDCE0E8, 0xEFF1F5, 0x8839EF)
        );

        // ThemeDefault keeps the theme accent; overrides pick the dark/light variant.
        assert_eq!(
            Palette::for_theme_and_accent(ThemeId::Nord, AccentColor::ThemeDefault),
            Palette::for_theme(ThemeId::Nord)
        );
        let mauve_latte =
            Palette::for_theme_and_accent(ThemeId::CatppuccinLatte, AccentColor::Mauve);
        assert_eq!(mauve_latte.blue, Hsla::from(rgb(0x7C3AED)));
        assert_eq!(
            mauve_latte.canvas,
            Palette::for_theme(ThemeId::CatppuccinLatte).canvas
        );
        let mauve_mocha =
            Palette::for_theme_and_accent(ThemeId::CatppuccinMocha, AccentColor::Mauve);
        assert_eq!(mauve_mocha.blue, Hsla::from(rgb(0xCBA6F7)));

        // Pastel accents get dark ink; deep accents keep white.
        let white: Hsla = rgb(0xFFFFFF).into();
        assert_ne!(ink_on(mauve_mocha.blue), white);
        assert_eq!(ink_on(mauve_latte.blue), white);
        assert_eq!(ink_on(Palette::for_theme(ThemeId::ObsidianPro).blue), white);
    }

    #[test]
    fn ui_prefs_round_trip_and_tolerate_corruption() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nested").join("ui-prefs.json");
        assert_eq!(UiPrefs::load(&path), UiPrefs::default());

        let prefs = UiPrefs {
            appearance: Appearance::Light,
            ui_mode: UiMode::Pro,
        };
        prefs.save(&path).expect("save");
        let raw = fs::read_to_string(&path).expect("read");
        assert!(raw.contains("\"light\"") && raw.contains("\"pro\""));
        assert_eq!(UiPrefs::load(&path), prefs);

        fs::write(&path, "{not json").expect("corrupt");
        assert_eq!(UiPrefs::load(&path), UiPrefs::default());
    }

    #[test]
    fn shortcut_mapper_covers_all_console_bindings() {
        let cases = [
            ("space", false, ShortcutAction::ToggleAudition),
            ("m", false, ShortcutAction::ToggleSelectedMonitorMute),
            ("M", true, ShortcutAction::ToggleSelectedStreamMute),
            ("s", false, ShortcutAction::ToggleSelectedSolo),
            ("l", false, ShortcutAction::ToggleSelectedLink),
            ("b", false, ShortcutAction::ToggleSelectedDspBypass),
            ("up", false, ShortcutAction::AdjustSelectedMonitorGain(1.5)),
            (
                "down",
                false,
                ShortcutAction::AdjustSelectedMonitorGain(-1.5),
            ),
            ("left", false, ShortcutAction::SelectAdjacentChannel(-1)),
            ("right", false, ShortcutAction::SelectAdjacentChannel(1)),
            ("f1", false, ShortcutAction::ToggleHelp),
            ("F1", true, ShortcutAction::ToggleHelp),
            ("escape", false, ShortcutAction::Dismiss),
        ];
        for (key, shift, action) in cases {
            assert_eq!(map_keystroke_to_action(key, shift), Some(action), "{key}");
        }
        assert_eq!(map_keystroke_to_action("x", false), None);
    }

    #[test]
    fn names_and_devices_resolve_in_plain_english() {
        let taken = ["Music", "Music 2"];
        assert_eq!(unique_name("Game", taken.iter().copied()), "Game");
        assert_eq!(unique_name("Music", taken.iter().copied()), "Music 3");
        assert_eq!(channel_kind_label(ChannelKind::Mic), "Microphone");

        let devices = vec![AudioDeviceInfo {
            id: "dev-a".into(),
            name: "Headphones".into(),
            direction: AudioDirection::Output,
            is_default: true,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        }];
        assert_eq!(
            device_display_name(Some("dev-a"), &devices, "Default"),
            "Headphones"
        );
        assert_eq!(device_display_name(None, &devices, "Default"), "Default");
        assert_eq!(
            device_display_name(Some("gone"), &devices, "Default"),
            "Disconnected device"
        );
    }
}
