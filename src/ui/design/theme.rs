//! 60-30-10 studio color system: 17 curated themes resolved into strict semantic roles,
//! accent overrides, WCAG-checked `ink_on`, and elevation shadows.

use gpui::{point, px, rgb, rgba, BoxShadow, Hsla, Rgba};
use serde::{Deserialize, Serialize};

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
    canvas: 0x101115,
    titlebar: 0x15171D,
    card: 0x1C1E26,
    elevated: 0x262934,
    hover: 0x2F3340,
    inset: 0x13151B,
    hairline_rgba: 0xFFFFFF14, // rgba(255,255,255,0.08)
    subtle_rgba: 0xFFFFFF0D,   // rgba(255,255,255,0.05)
    scrim_rgba: 0x05070BC8,
    ink: 0xF5F6F8,
    ink2: 0x9BA1AE,
    ink3: 0x646B78,
    blue: 0x006EE6,
    mint: 0x30D158,
    amber: 0xFF9F0A,
    red: 0xFF453A,
};

/// Wave Charcoal: Wave Link 3.0-style neutral matte dark charcoal (zero blue cast).
pub const WAVE_CHARCOAL_TOKENS: Tokens = Tokens {
    canvas: 0x1C1C1C,
    titlebar: 0x141414,
    card: 0x262626,
    elevated: 0x333333,
    hover: 0x3D3D3D,
    inset: 0x171717,
    hairline_rgba: 0xFFFFFF18,
    subtle_rgba: 0xFFFFFF0F,
    scrim_rgba: 0x000000C8,
    ink: 0xF2F2F2,
    ink2: 0xA6A6A6,
    ink3: 0x737373,
    blue: 0x22C55E,
    mint: 0x22C55E,
    amber: 0xF59E0B,
    red: 0xDC4C4C,
};

/// Studio Light, calm matte daylight console: glare-free stone surfaces, rich ink & crisp icons.
pub const LIGHT_TOKENS: Tokens = Tokens {
    canvas: 0xC7CDD6,
    titlebar: 0xBAC1CC,
    card: 0xD5DBE3,
    elevated: 0xC3CAD4,
    hover: 0xB4BCC8,
    inset: 0xB8C0CC,
    hairline_rgba: 0x11162238,
    subtle_rgba: 0x1116221F,
    scrim_rgba: 0x0B0F198C,
    ink: 0x0F141D,
    ink2: 0x2B3342,
    ink3: 0x434D60,
    blue: 0x0052B4,
    mint: 0x116634,
    amber: 0x8A4800,
    red: 0xB91C1C,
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

/// Catppuccin Mocha (tuned canvas/surface step so borderless tiles pop cleanly off the canvas).
pub const CATPPUCCIN_MOCHA_TOKENS: Tokens = Tokens {
    canvas: 0x14141F,
    titlebar: 0x11111B,
    card: 0x222336,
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

/// Catppuccin Latte, calm daylight edition: toned-down lavender stone, deep ink & icons.
pub const CATPPUCCIN_LATTE_TOKENS: Tokens = Tokens {
    canvas: 0xC6CBD7,
    titlebar: 0xB9BFCF,
    card: 0xD5DAE5,
    elevated: 0xC2C8D6,
    hover: 0xB3BACB,
    inset: 0xB7BECE,
    hairline_rgba: 0x1E203038,
    subtle_rgba: 0x1E20301F,
    scrim_rgba: 0x11111B8C,
    ink: 0x181A2B,
    ink2: 0x32364F,
    ink3: 0x4A4F6B,
    blue: 0x6E27D9,
    mint: 0x186622,
    amber: 0x8A4A00,
    red: 0xBA1437,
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

/// Returns the static color token set for any of the 17 curated themes.
pub const fn tokens_for_theme(theme: ThemeId) -> &'static Tokens {
    match theme {
        ThemeId::ObsidianPro => &DARK_TOKENS,
        ThemeId::WaveCharcoal => &WAVE_CHARCOAL_TOKENS,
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

/// Resolved GPUI colors for the active appearance, as strict 60-30-10 semantic roles:
/// ~60% neutral canvas/chrome, ~30% surfaces + text, ~10% accent (selection, primary actions).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub bg_canvas: Hsla,
    /// Titlebar + sidebar chrome.
    pub bg_sidebar: Hsla,
    /// Cards and panels.
    pub bg_surface: Hsla,
    /// Popovers, raised controls, and active-row bases.
    pub bg_elevated: Hsla,
    pub bg_hover: Hsla,
    /// Selected nav row / pressed segment: elevated surface tinted ~10% toward the accent.
    pub bg_active: Hsla,
    /// Recessed wells: meter troughs, slider tracks, text fields.
    pub bg_inset: Hsla,
    /// Translucent neutral wash for quiet chips and zebra rows.
    pub bg_subtle: Hsla,
    pub scrim: Hsla,
    pub border_subtle: Hsla,
    pub border_default: Hsla,
    pub border_strong: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_subtle: Hsla,
    /// Accent-hued text/icons sitting on cards (>= 6.5:1 dark, >= 4.5:1 light vs `bg_surface`).
    pub text_accent: Hsla,
    /// Text/icon color on a solid `accent` fill (WCAG >= 4.5:1, see [`ink_on`]).
    pub accent_fg: Hsla,
    pub success: Hsla,
    pub warn: Hsla,
    pub danger: Hsla,
    /// Muted routing tile: `bg_surface` tinted toward `danger` (Wave Link's deep-red cell).
    pub muted_surface: Hsla,
    /// Outline for the mute-X button on a `muted_surface` tile (>= 3:1 against it).
    pub muted_border: Hsla,
    /// Crisp white used for slider thumbs and switch knobs; text on accents uses `accent_fg`.
    pub white: Hsla,
    /// `true` for dark canvases; drives modal shadows, rims, and the brand mark.
    pub is_dark: bool,
}

/// Step `color` toward `toward` in 5% increments until it reaches `target`:1 against `surface`.
fn nudge_to_contrast(color: Hsla, toward: Hsla, surface: Hsla, target: f32) -> Hsla {
    (0..=20)
        .map(|step| mix(color, toward, step as f32 * 0.05))
        .find(|c| contrast_ratio(*c, surface) >= target)
        .unwrap_or(toward)
}

impl Palette {
    pub fn for_theme(theme: ThemeId) -> Self {
        Self::for_theme_and_accent(theme, AccentColor::ThemeDefault)
    }

    /// Theme surfaces with the user's accent override applied to every accent-derived role.
    pub fn for_theme_and_accent(theme: ThemeId, accent: AccentColor) -> Self {
        let mut pal = Self::from_tokens(tokens_for_theme(theme));
        if let Some(hex) = accent.resolve_hex(theme.is_dark()) {
            pal.set_accent(rgb(hex).into());
        }
        pal
    }

    pub fn from_tokens(t: &Tokens) -> Self {
        let is_dark = hex_brightness(t.canvas) < 128;
        let text_primary: Hsla = rgb(t.ink).into();
        let (border_default, border_strong) = if is_dark { (0.14, 0.24) } else { (0.24, 0.40) };
        let accent: Hsla = rgb(t.blue).into();
        let bg_elevated: Hsla = rgb(t.elevated).into();
        let (bg_surface, danger): (Hsla, Hsla) = (rgb(t.card).into(), rgb(t.red).into());
        let muted_surface = mix(bg_surface, danger, if is_dark { 0.15 } else { 0.18 });
        let toward: Hsla = rgb(if is_dark { 0xFFFFFF } else { 0x000000 }).into();
        let mut pal = Self {
            bg_canvas: rgb(t.canvas).into(),
            bg_sidebar: rgb(t.titlebar).into(),
            bg_surface,
            bg_elevated,
            bg_hover: rgb(t.hover).into(),
            bg_active: bg_elevated,
            bg_inset: rgb(t.inset).into(),
            bg_subtle: rgba(t.subtle_rgba).into(),
            scrim: rgba(t.scrim_rgba).into(),
            border_subtle: rgba(t.hairline_rgba).into(),
            border_default: alpha(text_primary, border_default),
            border_strong: alpha(text_primary, border_strong),
            text_primary,
            text_secondary: rgb(t.ink2).into(),
            text_muted: rgb(t.ink3).into(),
            accent,
            accent_hover: accent,
            accent_subtle: accent,
            text_accent: accent,
            accent_fg: accent,
            success: rgb(t.mint).into(),
            warn: rgb(t.amber).into(),
            danger,
            muted_surface,
            muted_border: nudge_to_contrast(danger, toward, muted_surface, 3.0),
            white: rgb(0xFFFFFF).into(),
            is_dark,
        };
        pal.set_accent(accent);
        pal
    }

    /// Sets the 10% accent and re-derives its hover / subtle / foreground / active-row roles.
    fn set_accent(&mut self, accent: Hsla) {
        let (toward, hover_amount) = if self.is_dark {
            (self.white, 0.12)
        } else {
            (rgb(0x000000).into(), 0.10)
        };
        self.accent = accent;
        self.accent_hover = mix(accent, toward, hover_amount);
        self.accent_subtle = alpha(accent, if self.is_dark { 0.16 } else { 0.12 });
        self.accent_fg = ink_on(accent);
        // Lift (dark) or deepen (light) the accent in 5% steps until it reads as text on cards.
        let target = if self.is_dark { 6.5 } else { 4.5 };
        self.text_accent = nudge_to_contrast(accent, toward, self.bg_surface, target);
        self.bg_active = mix(
            self.bg_elevated,
            accent,
            if self.is_dark { 0.12 } else { 0.14 },
        );
    }

    /// Nudges an arbitrary accent/channel/mix color toward ink or white so icons and text using it
    /// stay legible (`>= 4.5:1`) on `bg_surface` in both light and dark themes.
    pub fn tint_on_surface(&self, color: Hsla) -> Hsla {
        let toward: Hsla = rgb(if self.is_dark { 0xFFFFFF } else { 0x000000 }).into();
        nudge_to_contrast(color, toward, self.bg_surface, 4.5)
    }
}

/// YIQ perceived brightness (`0..=255`) of a `0xRRGGBB` color.
const fn hex_brightness(hex: u32) -> u32 {
    (((hex >> 16) & 0xFF) * 299 + ((hex >> 8) & 0xFF) * 587 + (hex & 0xFF) * 114) / 1000
}

/// Opaque sRGB blend of `amount` (`0.0..=1.0`) of `to` over `from`.
pub fn mix(from: Hsla, to: Hsla, amount: f32) -> Hsla {
    let (a, b, t) = (from.to_rgb(), to.to_rgb(), amount.clamp(0.0, 1.0));
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: 1.0,
    }
    .into()
}

/// WCAG 2.x relative luminance of an sRGB color (`0.0` black ..= `1.0` white).
fn relative_luminance(color: Hsla) -> f32 {
    let c = color.to_rgb();
    let linear = |v: f32| {
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}

/// WCAG contrast ratio between two colors (`1.0..=21.0`).
pub fn contrast_ratio(a: Hsla, b: Hsla) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Legible text/icon color on a solid `bg` fill: crisp white whenever it clears WCAG AA
/// (4.5:1), otherwise whichever of white / near-black `#11111B` has more contrast.
pub fn ink_on(bg: Hsla) -> Hsla {
    let white: Hsla = rgb(0xFFFFFF).into();
    let near_black: Hsla = rgb(0x11111B).into();
    let white_ratio = contrast_ratio(white, bg);
    if white_ratio >= 4.5 || white_ratio >= contrast_ratio(near_black, bg) {
        white
    } else {
        near_black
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
        rgba(0xFFFFFF66).into()
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_palettes_use_system_accents_and_opaque_surfaces() {
        assert_eq!(Appearance::Dark.tokens().canvas, 0x101115);
        assert_eq!(Appearance::Dark.tokens().card, 0x1C1E26);
        assert_eq!(Appearance::Dark.tokens().elevated, 0x262934);
        assert_eq!(Appearance::Dark.tokens().blue, 0x006EE6);
        assert_eq!(Appearance::Dark.tokens().red, 0xFF453A);
        assert_eq!(Appearance::Light.tokens().canvas, 0xC7CDD6);
        assert_eq!(Appearance::Light.tokens().blue, 0x0052B4);
        assert_eq!(Appearance::Light.tokens().mint, 0x116634);
        assert_eq!(Appearance::Dark.toggled(), Appearance::Light);

        let dark = Appearance::Dark.palette();
        assert_eq!(dark.bg_surface.a, 1.0);
        assert!((dark.border_subtle.a - 0.08).abs() < 0.005);
        assert!((dark.bg_subtle.a - 0.05).abs() < 0.005);
        assert_eq!(opaque(alpha(dark.bg_surface, 0.3)).a, 1.0);
        assert!((Appearance::Light.palette().border_subtle.a - 0.22).abs() < 0.005);

        // All 17 curated themes have distinct canvases, opaque surfaces, and a matching is_dark.
        let canvases: Vec<u32> = ThemeId::ALL
            .into_iter()
            .map(|id| {
                let pal = Palette::for_theme(id);
                assert_eq!(pal.is_dark, id.is_dark(), "{id:?}");
                assert_eq!(pal.bg_canvas.a, 1.0);
                assert_eq!(pal.bg_surface.a, 1.0);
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
            (
                mocha.canvas,
                mocha.card,
                mocha.elevated,
                mocha.ink,
                mocha.blue
            ),
            (0x14141F, 0x222336, 0x313244, 0xCDD6F4, 0xCBA6F7)
        );
        let latte = tokens_for_theme(ThemeId::CatppuccinLatte);
        assert_eq!(
            (latte.canvas, latte.card, latte.blue),
            (0xC6CBD7, 0xD5DAE5, 0x6E27D9)
        );

        // ThemeDefault keeps the theme accent; overrides pick the dark/light variant.
        assert_eq!(
            Palette::for_theme_and_accent(ThemeId::Nord, AccentColor::ThemeDefault),
            Palette::for_theme(ThemeId::Nord)
        );
        let mauve_latte =
            Palette::for_theme_and_accent(ThemeId::CatppuccinLatte, AccentColor::Mauve);
        assert_eq!(mauve_latte.accent, Hsla::from(rgb(0x6D28D9)));
        assert_eq!(
            mauve_latte.bg_canvas,
            Palette::for_theme(ThemeId::CatppuccinLatte).bg_canvas
        );
        let mauve_mocha =
            Palette::for_theme_and_accent(ThemeId::CatppuccinMocha, AccentColor::Mauve);
        assert_eq!(mauve_mocha.accent, Hsla::from(rgb(0xCBA6F7)));

        // Pastel accents get dark ink; deep accents keep white.
        let white: Hsla = rgb(0xFFFFFF).into();
        assert_ne!(ink_on(mauve_mocha.accent), white);
        assert_eq!(ink_on(mauve_latte.accent), white);
        assert_eq!(mauve_latte.accent_fg, white);

        // Obsidian's deep blue (default and Electric Blue override) gets crisp white ink.
        assert_eq!(Palette::for_theme(ThemeId::ObsidianPro).accent_fg, white);
        let electric =
            Palette::for_theme_and_accent(ThemeId::ObsidianPro, AccentColor::ElectricBlue);
        assert_eq!(electric.accent_fg, white);
        assert!(contrast_ratio(white, electric.accent) >= 4.7);
        assert_ne!(ink_on(rgb(0x88C0D0).into()), white); // Nord frost stays dark ink.
        assert_ne!(ink_on(rgb(0xEBBCBA).into()), white); // Rose Pine rose stays dark ink.
    }

    #[test]
    fn every_theme_and_accent_meets_wcag_contrast_on_accent_fills() {
        assert!((contrast_ratio(rgb(0xFFFFFF).into(), rgb(0x000000).into()) - 21.0).abs() < 0.01);
        for theme in ThemeId::ALL {
            for accent in AccentColor::ALL {
                let pal = Palette::for_theme_and_accent(theme, accent);
                let ratio = contrast_ratio(pal.accent_fg, pal.accent);
                assert!(ratio >= 4.5, "{theme:?}/{accent:?}: {ratio:.2}:1");
                // Derived roles stay opaque and tinted toward (not equal to) their bases.
                assert_eq!(pal.bg_active.a, 1.0);
                assert_ne!(pal.bg_active, pal.bg_elevated, "{theme:?}/{accent:?}");
                assert_eq!(pal.accent_hover.a, 1.0);
                assert!(pal.border_strong.a > pal.border_default.a);
                // Accent text on cards: >= 6.5:1 on dark canvases, WCAG AA on light ones.
                let text = contrast_ratio(pal.text_accent, pal.bg_surface);
                let floor = if pal.is_dark { 6.5 } else { 4.5 };
                assert!(
                    text >= floor,
                    "{theme:?}/{accent:?} text_accent: {text:.2}:1"
                );
            }
        }
    }

    #[test]
    fn muted_tiles_stay_legible_and_red_tinted_in_every_theme() {
        for theme in ThemeId::ALL {
            let pal = Palette::for_theme(theme);
            assert_eq!(pal.muted_surface.a, 1.0);
            assert_ne!(pal.muted_surface, pal.bg_surface, "{theme:?}");
            let ink = contrast_ratio(pal.text_primary, pal.muted_surface);
            assert!(ink >= 4.5, "{theme:?} text on muted_surface: {ink:.2}:1");
            let ring = contrast_ratio(pal.muted_border, pal.muted_surface);
            assert!(ring >= 3.0, "{theme:?} muted_border: {ring:.2}:1");
        }
        // Obsidian Pro lands on Wave Link's deep red tile and keeps #006EE6 for fills.
        let obsidian = Palette::for_theme(ThemeId::ObsidianPro);
        assert_eq!(obsidian.accent, Hsla::from(rgb(0x006EE6)));
        let red = obsidian.muted_surface.to_rgb();
        assert!(red.r > red.g && red.r > red.b && red.r < 0.3, "{red:?}");

        // Wave Charcoal keeps strictly neutral (zero blue cast) matte dark surfaces.
        let wc = tokens_for_theme(ThemeId::WaveCharcoal);
        for surface in [
            wc.canvas,
            wc.titlebar,
            wc.card,
            wc.elevated,
            wc.hover,
            wc.inset,
        ] {
            let (r, g, b) = (
                (surface >> 16) & 0xFF,
                (surface >> 8) & 0xFF,
                surface & 0xFF,
            );
            assert_eq!(
                (r, g),
                (g, b),
                "Wave Charcoal surface 0x{surface:06X} must be neutral"
            );
        }
    }

    #[test]
    fn light_themes_are_glare_free_with_accessible_text_and_icon_contrast() {
        for theme in [ThemeId::StudioLight, ThemeId::CatppuccinLatte] {
            let t = tokens_for_theme(theme);
            let pal = Palette::for_theme(theme);
            assert!(!pal.is_dark, "{theme:?} must be light");

            // Calm daylight surfaces: no blinding near-white cards, clear card > canvas > titlebar hierarchy.
            let card_b = hex_brightness(t.card);
            let canvas_b = hex_brightness(t.canvas);
            let title_b = hex_brightness(t.titlebar);
            assert!(
                card_b <= 222,
                "{theme:?} card brightness {card_b} is too bright/glaring"
            );
            assert!(
                card_b > canvas_b && canvas_b > title_b,
                "{theme:?} surface hierarchy must step card({card_b}) > canvas({canvas_b}) > titlebar({title_b})"
            );

            // Text & icon ink hierarchy stays crisp on cards, canvas, and titlebar/sidebar.
            assert!(
                contrast_ratio(pal.text_primary, pal.bg_surface) >= 9.0,
                "{theme:?} primary ink on card"
            );
            assert!(
                contrast_ratio(pal.text_secondary, pal.bg_surface) >= 6.5,
                "{theme:?} secondary ink on card"
            );
            assert!(
                contrast_ratio(pal.text_muted, pal.bg_surface) >= 4.8,
                "{theme:?} muted ink on card"
            );
            assert!(
                contrast_ratio(pal.text_secondary, pal.bg_sidebar) >= 5.5,
                "{theme:?} secondary icons on sidebar/titlebar"
            );
            assert!(
                contrast_ratio(pal.text_muted, pal.bg_sidebar) >= 4.0,
                "{theme:?} muted text on sidebar/titlebar"
            );

            // Semantic icon colors (accent, success, warn, danger) read cleanly on light cards.
            for (name, color) in [
                ("accent", pal.accent),
                ("success", pal.success),
                ("warn", pal.warn),
                ("danger", pal.danger),
            ] {
                let ratio = contrast_ratio(color, pal.bg_surface);
                assert!(
                    ratio >= 4.5,
                    "{theme:?} {name} icon contrast on card too low: {ratio:.2}:1"
                );
            }

            // Custom pastel hexes (e.g. sky cyan / mint) get deepened cleanly for light surfaces.
            for hex in ["#38BDF8", "#64D2FF", "#30D158", "#F97316"] {
                let raw = parse_hex_color(hex, pal.accent);
                let adapted = pal.tint_on_surface(raw);
                let ratio = contrast_ratio(adapted, pal.bg_surface);
                assert!(
                    ratio >= 4.5,
                    "{theme:?} tint_on_surface({hex}) contrast too low: {ratio:.2}:1"
                );
            }
        }
    }
}
