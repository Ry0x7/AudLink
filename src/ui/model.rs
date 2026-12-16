//! Pure UI view-model helpers: navigation pages, persisted UI prefs, fader/meter taper
//! math, plain-English formatters, and the keyboard shortcut mapper.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::audio::app_discovery::display_name;
use crate::domain::models::{
    AudioDeviceInfo, AudioSource, ChannelKind, VoicePreset, MAX_GAIN_DB, MIN_GAIN_DB,
};
use crate::ui::design::theme::Appearance;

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

// Meter range in dBFS.
pub const METER_MIN_DB: f32 = -60.0;
pub const METER_MAX_DB: f32 = 0.0;

// ---------------------------------------------------------------------------
// Persisted UI preferences
// ---------------------------------------------------------------------------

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
    if !ratio.is_finite() || ratio <= 0.005 {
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

/// Converts a linear `[0.0, 1.0]` UI per-app volume slider position into a Windows
/// `ISimpleAudioVolume` scalar `[0.0, 1.0]` using a perceptual audio taper (`t^2.6`),
/// giving fine control near the bottom and snapping `<= 0.5%` cleanly to silence (`0.0`).
pub fn app_volume_slider_to_scalar(slider_ratio: f32) -> f32 {
    if !slider_ratio.is_finite() || slider_ratio <= 0.005 {
        return 0.0;
    }
    if slider_ratio >= 0.999 {
        return 1.0;
    }
    slider_ratio.clamp(0.0, 1.0).powf(2.6)
}

/// Inverse of [`app_volume_slider_to_scalar`]: converts a Windows `[0.0, 1.0]` session
/// scalar back into the perceptual `[0.0, 1.0]` UI slider position.
pub fn app_volume_scalar_to_slider(scalar: f32) -> f32 {
    if !scalar.is_finite() || scalar <= 1e-6 {
        return 0.0;
    }
    if scalar >= 1.0 {
        return 1.0;
    }
    scalar.clamp(0.0, 1.0).powf(1.0 / 2.6)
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
pub const VOICE_PRESETS: [(VoicePreset, &str); 7] = [
    (VoicePreset::Natural, "Natural"),
    (VoicePreset::Broadcast, "Broadcast"),
    (VoicePreset::PodcastWarm, "Podcast Warm"),
    (VoicePreset::CrispClear, "Crisp Clear"),
    (VoicePreset::QuietRoom, "Quiet Room"),
    (VoicePreset::StudioAutoLevel, "Auto-Level"),
    (VoicePreset::GamingComms, "Gaming Comms"),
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
        assert_eq!(ratio_to_gain_db(0.005), MIN_GAIN_DB);
        // Monotonic across the whole travel.
        let mut prev = -1.0;
        for step in 0..=100 {
            let r = gain_db_to_ratio(ratio_to_gain_db(step as f32 / 100.0));
            assert!(r >= prev);
            prev = r;
        }
    }

    #[test]
    fn app_volume_taper_gives_headroom_at_low_slider_and_snaps_bottom_to_zero() {
        assert_eq!(app_volume_slider_to_scalar(0.0), 0.0);
        assert_eq!(app_volume_slider_to_scalar(0.005), 0.0);
        assert_eq!(app_volume_slider_to_scalar(-0.2), 0.0);
        assert_eq!(app_volume_slider_to_scalar(f32::NAN), 0.0);
        assert_eq!(app_volume_slider_to_scalar(1.0), 1.0);
        assert_eq!(app_volume_slider_to_scalar(0.9995), 1.0);
        // 4% slider position should be quiet (~0.00023 / -72.7 dB), not linear -28 dB!
        let at_4pct = app_volume_slider_to_scalar(0.04);
        assert!(at_4pct > 0.0 && at_4pct < 0.0005, "at_4pct={at_4pct}");
        assert_eq!(app_volume_scalar_to_slider(0.0), 0.0);
        assert_eq!(app_volume_scalar_to_slider(1.0), 1.0);
        for &pos in &[0.02_f32, 0.04, 0.15, 0.5, 0.85, 1.0] {
            let scalar = app_volume_slider_to_scalar(pos);
            let round = app_volume_scalar_to_slider(scalar);
            assert!(
                (round - pos).abs() < 0.002,
                "pos={pos} scalar={scalar} round={round}"
            );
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
