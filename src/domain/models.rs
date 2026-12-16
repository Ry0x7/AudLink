use std::collections::HashSet;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{AudTatoError, Result};

pub const MAX_CHANNELS: usize = 16;
pub const MAX_CUSTOM_MIXES: usize = 8;
pub const MAX_CHANNEL_PLUGINS: usize = 8;
pub const MAX_PLUGIN_PARAMS: usize = 512;
/// Upper bound for device ids, process names and plugin paths/ids.
pub const MAX_IDENT_LEN: usize = 1_024;
pub const MAX_NAME_LEN: usize = 48;

pub const MIN_GAIN_DB: f32 = -96.0;
pub const MAX_GAIN_DB: f32 = 12.0;
pub const MIN_INPUT_TRIM_DB: f32 = -24.0;
pub const MAX_INPUT_TRIM_DB: f32 = 24.0;

pub const MIN_EQ_FREQ_HZ: f32 = 20.0;
pub const MAX_EQ_FREQ_HZ: f32 = 20_000.0;
pub const MIN_EQ_Q: f32 = 0.1;
pub const MAX_EQ_Q: f32 = 20.0;
pub const MIN_EQ_GAIN_DB: f32 = -24.0;
pub const MAX_EQ_GAIN_DB: f32 = 24.0;

pub const MIN_GATE_THRESHOLD_DB: f32 = -96.0;
pub const MAX_GATE_THRESHOLD_DB: f32 = 0.0;
pub const MIN_GATE_ATTACK_MS: f32 = 0.1;
pub const MAX_GATE_ATTACK_MS: f32 = 200.0;
pub const MIN_GATE_HOLD_MS: f32 = 0.0;
pub const MAX_GATE_HOLD_MS: f32 = 2_000.0;
pub const MIN_GATE_RELEASE_MS: f32 = 5.0;
pub const MAX_GATE_RELEASE_MS: f32 = 2_000.0;
pub const MIN_GATE_HYSTERESIS_DB: f32 = 0.0;
pub const MAX_GATE_HYSTERESIS_DB: f32 = 18.0;
pub const MIN_GATE_RANGE_DB: f32 = -80.0;
pub const MAX_GATE_RANGE_DB: f32 = 0.0;

pub const MIN_COMP_THRESHOLD_DB: f32 = -60.0;
pub const MAX_COMP_THRESHOLD_DB: f32 = 0.0;
pub const MIN_COMP_RATIO: f32 = 1.0;
pub const MAX_COMP_RATIO: f32 = 20.0;
pub const MIN_COMP_ATTACK_MS: f32 = 0.1;
pub const MAX_COMP_ATTACK_MS: f32 = 200.0;
pub const MIN_COMP_RELEASE_MS: f32 = 5.0;
pub const MAX_COMP_RELEASE_MS: f32 = 2_000.0;
pub const MIN_COMP_MAKEUP_DB: f32 = 0.0;
pub const MAX_COMP_MAKEUP_DB: f32 = 24.0;
pub const MIN_COMP_KNEE_DB: f32 = 0.0;
pub const MAX_COMP_KNEE_DB: f32 = 24.0;

pub const MIN_AGC_TARGET_LUFS: f32 = -30.0;
pub const MAX_AGC_TARGET_LUFS: f32 = -6.0;
pub const MAX_AGC_BOOST_DB: f32 = 30.0;
pub const MAX_AGC_CUT_DB: f32 = 24.0;
pub const MIN_AGC_FLOOR_DB: f32 = -80.0;
pub const MAX_AGC_FLOOR_DB: f32 = -25.0;

pub const MIN_DUCK_DEPTH_DB: f32 = 1.0;
pub const MAX_DUCK_DEPTH_DB: f32 = 24.0;
pub const MIN_DUCK_THRESHOLD_DB: f32 = -60.0;
pub const MAX_DUCK_THRESHOLD_DB: f32 = -6.0;
pub const MIN_DUCK_ATTACK_MS: f32 = 2.0;
pub const MAX_DUCK_ATTACK_MS: f32 = 100.0;
pub const MIN_DUCK_RELEASE_MS: f32 = 40.0;
pub const MAX_DUCK_RELEASE_MS: f32 = 2_000.0;

pub const MIN_LIMITER_CEILING_DB: f32 = -24.0;
pub const MAX_LIMITER_CEILING_DB: f32 = 0.0;
pub const MIN_LIMITER_RELEASE_MS: f32 = 5.0;
pub const MAX_LIMITER_RELEASE_MS: f32 = 1_000.0;

pub const MIN_SPATIAL_AZIMUTH_DEG: f32 = -180.0;
pub const MAX_SPATIAL_AZIMUTH_DEG: f32 = 180.0;
pub const MIN_SPATIAL_WIDTH: f32 = 0.0;
pub const MAX_SPATIAL_WIDTH: f32 = 2.0;
pub const MIN_SPATIAL_DEPTH: f32 = 0.0;
pub const MAX_SPATIAL_DEPTH: f32 = 1.0;
pub const MIN_SPATIAL_CROSSFEED: f32 = 0.0;
pub const MAX_SPATIAL_CROSSFEED: f32 = 1.0;
pub const MIN_SPATIAL_ORBIT_RATE_HZ: f32 = 0.05;
pub const MAX_SPATIAL_ORBIT_RATE_HZ: f32 = 1.5;

pub const MIN_ANTI_FEEDBACK_SHIFT_HZ: f32 = 0.0;
pub const MAX_ANTI_FEEDBACK_SHIFT_HZ: f32 = 10.0;
pub const DEFAULT_ANTI_FEEDBACK_SHIFT_HZ: f32 = 4.0;

pub const SUPPORTED_SAMPLE_RATES: [u32; 5] = [44_100, 48_000, 88_200, 96_000, 192_000];
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;
pub const MIN_BUFFER_FRAMES: u32 = 32;
pub const MAX_BUFFER_FRAMES: u32 = 4_096;
pub const DEFAULT_BUFFER_FRAMES: u32 = 256;

/// Converts decibels in `[-96.0, +12.0]` to linear gain; `-96.0 dB` maps to exact silence.
#[inline]
pub fn db_to_linear(db: f32) -> f32 {
    if !db.is_finite() || db <= MIN_GAIN_DB {
        0.0
    } else {
        10.0_f32.powf(db / 20.0)
    }
}

/// Converts a non-negative linear amplitude to decibels clamped to `[MIN_GAIN_DB, MAX_GAIN_DB]`.
#[inline]
pub fn linear_to_db(linear: f32) -> f32 {
    if !linear.is_finite() || linear <= 0.0 {
        MIN_GAIN_DB
    } else {
        (20.0 * linear.log10()).clamp(MIN_GAIN_DB, MAX_GAIN_DB)
    }
}

/// Stable unique identifier for a mixer channel strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ChannelId(pub Uuid);

impl ChannelId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}

impl Default for ChannelId {
    fn default() -> Self {
        Self::new()
    }
}

impl From<Uuid> for ChannelId {
    fn from(value: Uuid) -> Self {
        Self(value)
    }
}

impl fmt::Display for ChannelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for ChannelId {
    type Err = AudTatoError;

    fn from_str(s: &str) -> Result<Self> {
        Uuid::parse_str(s)
            .map(Self)
            .map_err(|_| AudTatoError::validation("channel_id", "must be a valid UUID"))
    }
}

/// Logical channel source category mirroring Wave Link virtual/hardware inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    System,
    Game,
    Music,
    VoiceChat,
    Browser,
    Sfx,
    Mic,
    Aux,
    Custom,
}

impl ChannelKind {
    /// Default studio hex accent color used by channel strips when no override is supplied.
    pub const fn default_accent_hex(self) -> &'static str {
        match self {
            Self::System => "#3B82F6",
            Self::Game => "#EF4444",
            Self::Music => "#A855F7",
            Self::VoiceChat => "#22C55E",
            Self::Browser => "#F59E0B",
            Self::Sfx => "#EC4899",
            Self::Mic => "#06B6D4",
            Self::Aux => "#14B8A6",
            Self::Custom => "#94A3B8",
        }
    }
}

/// Infers a matching studio `ChannelKind` from an executable or display name.
pub fn infer_channel_kind_for_app(process_name: &str) -> ChannelKind {
    let lower = process_name.trim().to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    match stem {
        "discord" | "teams" | "ms-teams" | "zoom" | "slack" | "ts3client_win64" => {
            ChannelKind::VoiceChat
        }
        "spotify" | "spotifast" | "itunes" | "applemusic" | "foobar2000" | "musicbee" | "vlc" => {
            ChannelKind::Music
        }
        "chrome" | "msedge" | "firefox" | "brave" | "opera" | "vivaldi" | "arc" => {
            ChannelKind::Browser
        }
        _ => ChannelKind::Game,
    }
}

/// Output mix bus identifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputBus {
    Monitor,
    Stream,
}

/// Which mix is auditioned on the physical monitoring device(s).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditionMode {
    #[default]
    Monitor,
    Stream,
    Both,
}

impl AuditionMode {
    /// Legacy 2-way `OutputBus` mirror (`Both` maps to `Monitor` for old callers).
    pub const fn to_output_bus(self) -> OutputBus {
        match self {
            Self::Monitor | Self::Both => OutputBus::Monitor,
            Self::Stream => OutputBus::Stream,
        }
    }
}

impl From<OutputBus> for AuditionMode {
    fn from(bus: OutputBus) -> Self {
        match bus {
            OutputBus::Monitor => Self::Monitor,
            OutputBus::Stream => Self::Stream,
        }
    }
}

/// Resolved listening target across built-in mixes, non-doubling `Both`, and dynamic Custom Mixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuditionTarget {
    Monitor,
    Stream,
    Both,
    Custom { id: MixId },
}

/// Active physical listening destination(s) when Dual Output (Headset/IEM + Speakers) is enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DualOutputMode {
    #[default]
    Primary,
    Secondary,
    Both,
}

impl fmt::Display for OutputBus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Monitor => f.write_str("monitor"),
            Self::Stream => f.write_str("stream"),
        }
    }
}

impl FromStr for OutputBus {
    type Err = AudTatoError;

    fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "monitor" => Ok(Self::Monitor),
            "stream" => Ok(Self::Stream),
            _ => Err(AudTatoError::validation(
                "bus",
                "must be `monitor` or `stream`",
            )),
        }
    }
}

/// Voicemeeter Banana-style output bus: A1–A3 hardware outs, B1–B2 virtual outs.
///
/// `A1` is the legacy Monitor bus and `B1` the legacy Stream bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BananaBus {
    A1,
    A2,
    A3,
    B1,
    B2,
}

impl BananaBus {
    pub const ALL: [Self; 5] = [Self::A1, Self::A2, Self::A3, Self::B1, Self::B2];

    /// `A*` buses follow the channel's Monitor gain/mute/solo; `B*` buses follow Stream.
    pub const fn is_hardware(self) -> bool {
        matches!(self, Self::A1 | Self::A2 | Self::A3)
    }
}

impl From<OutputBus> for BananaBus {
    fn from(bus: OutputBus) -> Self {
        match bus {
            OutputBus::Monitor => Self::A1,
            OutputBus::Stream => Self::B1,
        }
    }
}

impl fmt::Display for BananaBus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::A1 => "a1",
            Self::A2 => "a2",
            Self::A3 => "a3",
            Self::B1 => "b1",
            Self::B2 => "b2",
        })
    }
}

impl FromStr for BananaBus {
    type Err = AudTatoError;

    /// Accepts `a1`/`monitor`, `a2`, `a3`, `b1`/`stream`, `b2` (case-insensitive).
    fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "a1" | "monitor" => Ok(Self::A1),
            "a2" => Ok(Self::A2),
            "a3" => Ok(Self::A3),
            "b1" | "stream" => Ok(Self::B1),
            "b2" => Ok(Self::B2),
            _ => Err(AudTatoError::validation(
                "bus",
                "must be one of `monitor`/`a1`, `a2`, `a3`, `stream`/`b1`, `b2`",
            )),
        }
    }
}

/// Per-channel A1–A3 / B1–B2 routing switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BusRoutingMatrix {
    pub a1: bool,
    pub a2: bool,
    pub a3: bool,
    pub b1: bool,
    pub b2: bool,
}

impl Default for BusRoutingMatrix {
    fn default() -> Self {
        Self {
            a1: true,
            a2: false,
            a3: false,
            b1: true,
            b2: false,
        }
    }
}

impl BusRoutingMatrix {
    pub const fn get(&self, bus: BananaBus) -> bool {
        match bus {
            BananaBus::A1 => self.a1,
            BananaBus::A2 => self.a2,
            BananaBus::A3 => self.a3,
            BananaBus::B1 => self.b1,
            BananaBus::B2 => self.b2,
        }
    }

    pub fn set(&mut self, bus: BananaBus, on: bool) {
        match bus {
            BananaBus::A1 => self.a1 = on,
            BananaBus::A2 => self.a2 = on,
            BananaBus::A3 => self.a3 = on,
            BananaBus::B1 => self.b1 = on,
            BananaBus::B2 => self.b2 = on,
        }
    }
}

/// Intellipan pad behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntellipanMode {
    /// `x`: warmth (-1) ↔ brightness (+1) tilt; `y`: mid presence cut (-1) ↔ boost (+1).
    #[default]
    ColorPanel,
    /// `x`: constant-power L/R pan; `y`: stereo width (-1 mono, 0 normal, +1 slight widen).
    StereoPan,
}

/// Voicemeeter Banana-style 2D Intellipan pad with independent Tone Color
/// (`color_x`, `color_y`) and Stereo Pan (`pan_x`, `pan_y`) coordinates in `[-1.0, 1.0]`.
///
/// `mode` selects the active UI tab; `x`/`y` mirror `active_xy()` for legacy callers/JSON.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize)]
pub struct IntellipanConfig {
    pub enabled: bool,
    pub mode: IntellipanMode,
    pub x: f32,
    pub y: f32,
    pub color_x: f32,
    pub color_y: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

impl IntellipanConfig {
    /// Coordinates for the currently selected UI tab (`mode`).
    pub const fn active_xy(&self) -> (f32, f32) {
        match self.mode {
            IntellipanMode::ColorPanel => (self.color_x, self.color_y),
            IntellipanMode::StereoPan => (self.pan_x, self.pan_y),
        }
    }

    /// Updates Tone Color (`Warm/Bright`, `Smooth/Presence`) without touching Stereo Pan.
    pub fn set_color(&mut self, x: f32, y: f32) {
        self.color_x = x;
        self.color_y = y;
        if self.mode == IntellipanMode::ColorPanel {
            self.x = x;
            self.y = y;
        }
    }

    /// Updates Stereo Pan (`L/R`, `Narrow/Wide`) without touching Tone Color.
    pub fn set_pan(&mut self, x: f32, y: f32) {
        self.pan_x = x;
        self.pan_y = y;
        if self.mode == IntellipanMode::StereoPan {
            self.x = x;
            self.y = y;
        }
    }

    /// Updates whichever pad (`mode`) is active, keeping legacy `x`/`y` synced.
    pub fn set_active_xy(&mut self, x: f32, y: f32) {
        match self.mode {
            IntellipanMode::ColorPanel => self.set_color(x, y),
            IntellipanMode::StereoPan => self.set_pan(x, y),
        }
    }

    /// Mirrors `active_xy()` into legacy `x`/`y`.
    pub fn sync_active_xy(&mut self) {
        let (ax, ay) = self.active_xy();
        self.x = ax;
        self.y = ay;
    }
}

impl<'de> Deserialize<'de> for IntellipanConfig {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Raw {
            enabled: bool,
            mode: IntellipanMode,
            x: Option<f32>,
            y: Option<f32>,
            color_x: Option<f32>,
            color_y: Option<f32>,
            pan_x: Option<f32>,
            pan_y: Option<f32>,
        }
        let raw = Raw::deserialize(deserializer)?;
        let has_split = raw.color_x.is_some()
            || raw.color_y.is_some()
            || raw.pan_x.is_some()
            || raw.pan_y.is_some();
        let (color_x, color_y, pan_x, pan_y) = if has_split {
            (
                raw.color_x.unwrap_or(0.0),
                raw.color_y.unwrap_or(0.0),
                raw.pan_x.unwrap_or(0.0),
                raw.pan_y.unwrap_or(0.0),
            )
        } else {
            let (lx, ly) = (raw.x.unwrap_or(0.0), raw.y.unwrap_or(0.0));
            match raw.mode {
                IntellipanMode::ColorPanel => (lx, ly, 0.0, 0.0),
                IntellipanMode::StereoPan => (0.0, 0.0, lx, ly),
            }
        };
        let (ax, ay) = match raw.mode {
            IntellipanMode::ColorPanel => (color_x, color_y),
            IntellipanMode::StereoPan => (pan_x, pan_y),
        };
        Ok(Self {
            enabled: raw.enabled,
            mode: raw.mode,
            x: raw.x.unwrap_or(ax),
            y: raw.y.unwrap_or(ay),
            color_x,
            color_y,
            pan_x,
            pan_y,
        })
    }
}

/// Per-channel input extraction applied before Intellipan and DSP.
///
/// `Stereo` is the universal default for laptop mics, IEM inline mics, USB mics, and headsets.
/// `MonoLeft` / `MonoRight` isolates a single preamp channel on 2-channel XLR audio interfaces
/// so an unplugged second input never injects hum or noise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputChannelMode {
    #[default]
    Stereo,
    MonoLeft,
    MonoRight,
    MonoSum,
}

/// Recommends an input extraction mode for a microphone device without assuming every user
/// owns a 2-channel XLR interface: returns `MonoLeft` only for multi-channel XLR interfaces,
/// and `Stereo` for USB mics, headsets, IEM inline mics, and laptop microphones.
pub fn recommended_mic_input_mode(device_name: Option<&str>, channels: u16) -> InputChannelMode {
    if channels < 2 {
        return InputChannelMode::Stereo;
    }
    let Some(lower) = device_name.map(|n| n.trim().to_ascii_lowercase()) else {
        return InputChannelMode::Stereo;
    };
    const TWO_CH_XLR_HINTS: &[&str] = &[
        "focusrite",
        "scarlett",
        "presonus",
        "audiobox",
        "steinberg",
        "behringer",
        "umc",
        "audient",
        "motu",
        "ssl 2",
        "volt",
        "minifuse",
        "mackie",
        "m-audio",
        "komplete audio",
        "goxlr",
        "wave xlr",
        "analogue 1 + 2",
        "analog 1 + 2",
    ];
    if TWO_CH_XLR_HINTS.iter().any(|k| lower.contains(k)) {
        InputChannelMode::MonoLeft
    } else {
        InputChannelMode::Stereo
    }
}

/// One-click voice chain presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoicePreset {
    #[default]
    Natural,
    Broadcast,
    PodcastWarm,
    CrispClear,
    QuietRoom,
    StudioAutoLevel,
    GamingComms,
    Custom,
}

impl VoicePreset {
    pub const ALL: [VoicePreset; 7] = [
        VoicePreset::Natural,
        VoicePreset::Broadcast,
        VoicePreset::PodcastWarm,
        VoicePreset::CrispClear,
        VoicePreset::QuietRoom,
        VoicePreset::StudioAutoLevel,
        VoicePreset::GamingComms,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            VoicePreset::Natural => "Natural",
            VoicePreset::Broadcast => "Broadcast",
            VoicePreset::PodcastWarm => "Podcast Warm",
            VoicePreset::CrispClear => "Crisp Clear",
            VoicePreset::QuietRoom => "Quiet Room",
            VoicePreset::StudioAutoLevel => "Studio Auto-Level",
            VoicePreset::GamingComms => "Gaming Comms",
            VoicePreset::Custom => "Custom",
        }
    }
}

/// Simple voice FX macros: preset label + 1-knob Comp and Gate amounts in `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SimpleFxConfig {
    pub preset: VoicePreset,
    pub comp_amount: f32,
    pub gate_amount: f32,
}

/// Biquad filter topology for an EQ band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EqBandKind {
    HighPass,
    LowShelf,
    Peak,
    HighShelf,
}

/// Optional high-pass filter stage before the 8-band parametric EQ.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HighPassFilterConfig {
    pub enabled: bool,
    pub freq_hz: f32,
    pub q: f32,
}

impl Default for HighPassFilterConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            freq_hz: 80.0,
            q: 0.707,
        }
    }
}

/// Single parametric EQ band parameters.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ParametricEqBand {
    pub kind: EqBandKind,
    pub enabled: bool,
    pub freq_hz: f32,
    pub gain_db: f32,
    pub q: f32,
}

/// Number of parametric EQ bands per channel.
pub const EQ_BAND_COUNT: usize = 8;

/// 8-band parametric biquad EQ plus optional high-pass rumble filter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct EqConfig {
    pub enabled: bool,
    pub high_pass: HighPassFilterConfig,
    /// Accepts legacy 4-band profiles; missing bands keep their 8-band defaults.
    #[serde(
        default = "default_eq_bands",
        deserialize_with = "deserialize_eq_bands"
    )]
    pub bands: [ParametricEqBand; EQ_BAND_COUNT],
}

const fn eq_band(kind: EqBandKind, freq_hz: f32, q: f32) -> ParametricEqBand {
    ParametricEqBand {
        kind,
        enabled: true,
        freq_hz,
        gain_db: 0.0,
        q,
    }
}

/// Default 8-band layout: 60 Hz low shelf, six peaks, 14 kHz high shelf (all flat).
pub fn default_eq_bands() -> [ParametricEqBand; EQ_BAND_COUNT] {
    [
        eq_band(EqBandKind::LowShelf, 60.0, 0.707),
        eq_band(EqBandKind::Peak, 150.0, 1.0),
        eq_band(EqBandKind::Peak, 350.0, 1.0),
        eq_band(EqBandKind::Peak, 800.0, 1.0),
        eq_band(EqBandKind::Peak, 1_800.0, 1.0),
        eq_band(EqBandKind::Peak, 4_000.0, 1.0),
        eq_band(EqBandKind::Peak, 8_000.0, 1.0),
        eq_band(EqBandKind::HighShelf, 14_000.0, 0.707),
    ]
}

/// Legacy 4-band profiles map onto the outer shelves plus the 350 Hz / 4 kHz peaks.
pub(crate) const LEGACY_4_BAND_SLOTS: [usize; 4] = [0, 2, 5, 7];

fn deserialize_eq_bands<'de, D>(
    deserializer: D,
) -> std::result::Result<[ParametricEqBand; EQ_BAND_COUNT], D::Error>
where
    D: serde::Deserializer<'de>,
{
    let bands = Vec::<ParametricEqBand>::deserialize(deserializer)?;
    let mut out = default_eq_bands();
    match bands.len() {
        EQ_BAND_COUNT => out.copy_from_slice(&bands),
        4 => {
            for (slot, band) in LEGACY_4_BAND_SLOTS.iter().zip(bands) {
                out[*slot] = band;
            }
        }
        n => {
            return Err(serde::de::Error::invalid_length(
                n,
                &"4 (legacy) or 8 EQ bands",
            ))
        }
    }
    Ok(out)
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            high_pass: HighPassFilterConfig::default(),
            bands: default_eq_bands(),
        }
    }
}

/// One-click tonal EQ curves applied on top of the default 8-band layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EqPreset {
    Flat,
    VoiceClarity,
    BroadcastWarmth,
    BassBoost,
    DeHarsh,
    Podcast,
    FpsFootsteps,
}

impl EqPreset {
    pub const ALL: [EqPreset; 7] = [
        EqPreset::Flat,
        EqPreset::VoiceClarity,
        EqPreset::BroadcastWarmth,
        EqPreset::BassBoost,
        EqPreset::DeHarsh,
        EqPreset::Podcast,
        EqPreset::FpsFootsteps,
    ];

    /// Per-band gains (dB) for the default 8-band layout, plus HPF enable.
    fn shape(self) -> ([f32; EQ_BAND_COUNT], bool) {
        match self {
            EqPreset::Flat => ([0.0; EQ_BAND_COUNT], false),
            EqPreset::VoiceClarity => ([-2.0, -1.0, -2.5, 0.0, 1.5, 3.0, 2.0, 1.5], true),
            EqPreset::BroadcastWarmth => ([3.0, 2.0, -1.5, 0.0, 1.0, 1.5, 0.0, -1.0], true),
            EqPreset::BassBoost => ([6.0, 3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], false),
            EqPreset::DeHarsh => ([0.0, 0.0, 0.0, 0.0, -1.5, -3.5, -4.0, -2.0], false),
            EqPreset::Podcast => ([1.5, 1.0, -3.0, -1.0, 1.0, 2.5, 1.0, 0.0], true),
            EqPreset::FpsFootsteps => ([-3.5, -2.0, -1.0, 0.5, 4.5, 4.0, 2.0, 0.0], true),
        }
    }

    /// Builds an enabled EQ with this preset's curve on the default band layout.
    pub fn to_eq_config(self) -> EqConfig {
        let (gains, hpf) = self.shape();
        let mut eq = EqConfig {
            enabled: self != EqPreset::Flat,
            ..EqConfig::default()
        };
        eq.high_pass.enabled = hpf;
        for (band, gain) in eq.bands.iter_mut().zip(gains) {
            band.gain_db = gain;
        }
        eq
    }
}

/// Noise gate DSP stage configuration.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NoiseGateConfig {
    pub enabled: bool,
    pub threshold_db: f32,
    pub attack_ms: f32,
    pub hold_ms: f32,
    pub release_ms: f32,
    /// Open-minus-close threshold hysteresis width in dB (`[0.0, 18.0]`).
    #[serde(default = "default_gate_hysteresis")]
    pub hysteresis_db: f32,
    /// Maximum attenuation depth when closed (`[-80.0, 0.0]` dB; `-60` = deep cut, `-14` = smooth expander).
    #[serde(default = "default_gate_range")]
    pub range_db: f32,
    /// Applies a ~120 Hz sidechain high-pass filter to the detector so desk bumps do not chatter the gate.
    #[serde(default = "default_true")]
    pub sidechain_hpf: bool,
}

const fn default_gate_hysteresis() -> f32 {
    4.0
}

const fn default_gate_range() -> f32 {
    -60.0
}

impl Default for NoiseGateConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold_db: -45.0,
            attack_ms: 5.0,
            hold_ms: 50.0,
            release_ms: 120.0,
            hysteresis_db: default_gate_hysteresis(),
            range_db: default_gate_range(),
            sidechain_hpf: true,
        }
    }
}

/// Feed-forward dynamics compressor stage configuration.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CompressorConfig {
    pub enabled: bool,
    pub threshold_db: f32,
    pub ratio: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub makeup_gain_db: f32,
    /// Soft-knee transition width in dB (`0.0` = hard knee, `[0.0, 24.0]`).
    #[serde(default = "default_comp_knee")]
    pub knee_db: f32,
}

const fn default_comp_knee() -> f32 {
    6.0
}

impl Default for CompressorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold_db: -18.0,
            ratio: 3.0,
            attack_ms: 10.0,
            release_ms: 100.0,
            makeup_gain_db: 0.0,
            knee_db: default_comp_knee(),
        }
    }
}

/// Speech-aware microphone Auto-Gain (AGC) leveller with noise-floor freeze.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoGainConfig {
    pub enabled: bool,
    /// Target speech loudness in LUFS (`[-30.0, -6.0]`, default `-18.0`).
    pub target_lufs: f32,
    /// Maximum automatic boost applied to quiet speech in dB (`[0.0, 30.0]`).
    pub max_boost_db: f32,
    /// Maximum automatic attenuation on loud shouting in dB (`[0.0, 24.0]`).
    pub max_cut_db: f32,
    /// Below this detector RMS (dBFS), AGC holds steady instead of boosting background fan hiss.
    pub noise_floor_db: f32,
    /// Adaptation responsiveness in `[0.0, 1.0]` (`0.0` slow broadcast leveller .. `1.0` snappy gaming comms).
    pub speed: f32,
}

impl Default for AutoGainConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            target_lufs: -18.0,
            max_boost_db: 18.0,
            max_cut_db: 12.0,
            noise_floor_db: -52.0,
            speed: 0.5,
        }
    }
}

/// One-click playback/gaming audio enhancement profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioEnhancerPreset {
    #[default]
    Off,
    WarmBass,
    MusicClarity,
    CinemaWide,
    NightMode,
    FpsFootsteps,
    Custom,
}

impl AudioEnhancerPreset {
    pub const ALL: [AudioEnhancerPreset; 6] = [
        AudioEnhancerPreset::Off,
        AudioEnhancerPreset::WarmBass,
        AudioEnhancerPreset::MusicClarity,
        AudioEnhancerPreset::CinemaWide,
        AudioEnhancerPreset::NightMode,
        AudioEnhancerPreset::FpsFootsteps,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            AudioEnhancerPreset::Off => "Off",
            AudioEnhancerPreset::WarmBass => "Warm Bass",
            AudioEnhancerPreset::MusicClarity => "Music Clarity",
            AudioEnhancerPreset::CinemaWide => "Cinema Wide",
            AudioEnhancerPreset::NightMode => "Night Mode",
            AudioEnhancerPreset::FpsFootsteps => "FPS Footsteps",
            AudioEnhancerPreset::Custom => "Custom",
        }
    }

    pub const fn to_config(self) -> AudioEnhancerConfig {
        match self {
            AudioEnhancerPreset::Off => AudioEnhancerConfig {
                enabled: false,
                preset: AudioEnhancerPreset::Off,
                bass_boost: 0.0,
                clarity: 0.0,
                stereo_width: 1.0,
                loudness_mode: 0.0,
                footsteps_boost: 0.0,
            },
            AudioEnhancerPreset::WarmBass => AudioEnhancerConfig {
                enabled: true,
                preset: AudioEnhancerPreset::WarmBass,
                bass_boost: 0.65,
                clarity: 0.2,
                stereo_width: 1.15,
                loudness_mode: 0.15,
                footsteps_boost: 0.0,
            },
            AudioEnhancerPreset::MusicClarity => AudioEnhancerConfig {
                enabled: true,
                preset: AudioEnhancerPreset::MusicClarity,
                bass_boost: 0.25,
                clarity: 0.65,
                stereo_width: 1.25,
                loudness_mode: 0.2,
                footsteps_boost: 0.0,
            },
            AudioEnhancerPreset::CinemaWide => AudioEnhancerConfig {
                enabled: true,
                preset: AudioEnhancerPreset::CinemaWide,
                bass_boost: 0.5,
                clarity: 0.45,
                stereo_width: 1.55,
                loudness_mode: 0.3,
                footsteps_boost: 0.0,
            },
            AudioEnhancerPreset::NightMode => AudioEnhancerConfig {
                enabled: true,
                preset: AudioEnhancerPreset::NightMode,
                bass_boost: 0.15,
                clarity: 0.35,
                stereo_width: 1.05,
                loudness_mode: 0.85,
                footsteps_boost: 0.0,
            },
            AudioEnhancerPreset::FpsFootsteps => AudioEnhancerConfig {
                enabled: true,
                preset: AudioEnhancerPreset::FpsFootsteps,
                bass_boost: 0.0,
                clarity: 0.4,
                stereo_width: 1.2,
                loudness_mode: 0.25,
                footsteps_boost: 0.8,
            },
            AudioEnhancerPreset::Custom => AudioEnhancerConfig {
                enabled: true,
                preset: AudioEnhancerPreset::Custom,
                bass_boost: 0.3,
                clarity: 0.3,
                stereo_width: 1.15,
                loudness_mode: 0.0,
                footsteps_boost: 0.0,
            },
        }
    }
}

/// Playback / gaming audio enhancer stage: Bass Boost, Clarity Exciter, FPS Footsteps,
/// Stereo Widener with `< 120 Hz` bass mono anchor, and Loudness / Night Mode.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioEnhancerConfig {
    pub enabled: bool,
    pub preset: AudioEnhancerPreset,
    /// Low-end punch & sub-harmonic weight in `[0.0, 1.0]`.
    pub bass_boost: f32,
    /// High-frequency sparkle & transient clarity in `[0.0, 1.0]`.
    pub clarity: f32,
    /// M/S stereo width above `120 Hz` in `[0.0, 2.0]` (`1.0` = neutral).
    pub stereo_width: f32,
    /// Upward night-listening levelling & explosion peak control in `[0.0, 1.0]`.
    pub loudness_mode: f32,
    /// Competitive game footsteps cue lift (`2–5 kHz`) + sub-rumble trim in `[0.0, 1.0]`.
    pub footsteps_boost: f32,
}

impl Default for AudioEnhancerConfig {
    fn default() -> Self {
        AudioEnhancerPreset::Off.to_config()
    }
}

/// Zero-latency channel auto-ducking triggered by active Microphone channels (`ChannelKind::Mic`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SidechainDuckConfig {
    pub enabled: bool,
    /// Attenuation depth in dB when mic speech crosses `threshold_db` (`[1.0, 24.0]`).
    pub depth_db: f32,
    /// Mic trigger threshold in dBFS (`[-60.0, -6.0]`).
    pub threshold_db: f32,
    /// Duck attack time constant in milliseconds (`[2.0, 100.0]`).
    pub attack_ms: f32,
    /// Duck recovery time constant in milliseconds (`[40.0, 2000.0]`).
    pub release_ms: f32,
}

impl Default for SidechainDuckConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            depth_db: 8.0,
            threshold_db: -32.0,
            attack_ms: 15.0,
            release_ms: 250.0,
        }
    }
}

/// Broadcast microphone enhancement stage: plosive pop reducer, breath control, warmth & presence.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceEnhancerConfig {
    pub enabled: bool,
    /// Dynamic sub-160 Hz P/B pop suppression in `[0.0, 1.0]`.
    pub plosive_reduction: f32,
    /// Gentle high-band unvoiced inhale breath reduction in `[0.0, 1.0]`.
    pub breath_control: f32,
    /// Low-mid body/chest warmth (~200 Hz) in `[0.0, 1.0]`.
    pub warmth: f32,
    /// Upper-mid vocal clarity & air (~4 kHz) in `[0.0, 1.0]`.
    pub presence: f32,
}

/// Brickwall peak limiter stage configuration.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LimiterConfig {
    pub enabled: bool,
    pub ceiling_db: f32,
    pub release_ms: f32,
}

impl Default for LimiterConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            ceiling_db: -1.0,
            release_ms: 50.0,
        }
    }
}

/// RNNoise neural noise suppression (48 kHz, 480-sample frames).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoiseSuppressionConfig {
    pub enabled: bool,
    /// Wet/dry blend in `[0.0, 1.0]`.
    pub strength: f32,
}

impl Default for NoiseSuppressionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            strength: 0.85,
        }
    }
}

/// Split-band de-esser: sidechain detector at `freq_hz` ducks only the sibilant band.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeEsserConfig {
    pub enabled: bool,
    pub freq_hz: f32,
    pub threshold_db: f32,
    /// Maximum attenuation of the sibilant band in dB.
    pub range_db: f32,
}

impl Default for DeEsserConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            freq_hz: 6_500.0,
            threshold_db: -24.0,
            range_db: 6.0,
        }
    }
}

/// Spatial & 8D audio operating mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpatialMode {
    #[default]
    Off,
    #[serde(rename = "spatial_3d", alias = "spatial3_d")]
    Spatial3D,
    #[serde(rename = "orbit_8d", alias = "orbit8_d")]
    Orbit8D,
}

/// Auto-orbit trajectory used when `SpatialMode::Orbit8D` is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrbitPattern {
    #[default]
    Clockwise,
    CounterClockwise,
    PingPong,
}

/// One-click spatial / audiophile staging presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpatialPreset {
    #[default]
    Off,
    AudiophileCrossfeed,
    #[serde(rename = "concert_hall_3d", alias = "concert_hall3_d")]
    ConcertHall3D,
    WideCinema,
    #[serde(rename = "orbit_8d_slow", alias = "orbit8_d_slow")]
    Orbit8DSlow,
    #[serde(rename = "orbit_8d_club", alias = "orbit8_d_club")]
    Orbit8DClub,
    BinauralGaming,
}

impl SpatialPreset {
    pub const ALL: [SpatialPreset; 7] = [
        Self::Off,
        Self::AudiophileCrossfeed,
        Self::ConcertHall3D,
        Self::WideCinema,
        Self::Orbit8DSlow,
        Self::Orbit8DClub,
        Self::BinauralGaming,
    ];

    pub fn to_spatial_config(self) -> SpatialConfig {
        match self {
            Self::Off => SpatialConfig::default(),
            Self::AudiophileCrossfeed => SpatialConfig {
                mode: SpatialMode::Spatial3D,
                azimuth_deg: 0.0,
                width: 1.0,
                depth: 0.0,
                crossfeed: 0.50,
                orbit_rate_hz: 0.20,
                orbit_pattern: OrbitPattern::Clockwise,
                bass_mono: true,
            },
            Self::ConcertHall3D => SpatialConfig {
                mode: SpatialMode::Spatial3D,
                azimuth_deg: 0.0,
                width: 1.35,
                depth: 0.55,
                crossfeed: 0.20,
                orbit_rate_hz: 0.20,
                orbit_pattern: OrbitPattern::Clockwise,
                bass_mono: true,
            },
            Self::WideCinema => SpatialConfig {
                mode: SpatialMode::Spatial3D,
                azimuth_deg: 0.0,
                width: 1.65,
                depth: 0.40,
                crossfeed: 0.10,
                orbit_rate_hz: 0.20,
                orbit_pattern: OrbitPattern::Clockwise,
                bass_mono: true,
            },
            Self::Orbit8DSlow => SpatialConfig {
                mode: SpatialMode::Orbit8D,
                azimuth_deg: 0.0,
                width: 1.25,
                depth: 0.45,
                crossfeed: 0.15,
                orbit_rate_hz: 0.12,
                orbit_pattern: OrbitPattern::Clockwise,
                bass_mono: true,
            },
            Self::Orbit8DClub => SpatialConfig {
                mode: SpatialMode::Orbit8D,
                azimuth_deg: 0.0,
                width: 1.50,
                depth: 0.60,
                crossfeed: 0.10,
                orbit_rate_hz: 0.35,
                orbit_pattern: OrbitPattern::PingPong,
                bass_mono: true,
            },
            Self::BinauralGaming => SpatialConfig {
                mode: SpatialMode::Spatial3D,
                azimuth_deg: 0.0,
                width: 1.45,
                depth: 0.25,
                crossfeed: 0.25,
                orbit_rate_hz: 0.20,
                orbit_pattern: OrbitPattern::Clockwise,
                bass_mono: true,
            },
        }
    }
}

/// Real-time binaural 3D spatializer, audiophile crossfeed, and 8D orbit stage.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpatialConfig {
    pub mode: SpatialMode,
    /// Horizontal angle in degrees (`-180..=180`; `0` = front, `+90` = right, `-90` = left).
    pub azimuth_deg: f32,
    /// Mid/Side stereo width multiplier (`0.0..=2.0`, default `1.0`).
    pub width: f32,
    /// Early-reflection / room-air depth (`0.0..=1.0`, default `0.30`).
    pub depth: f32,
    /// Audiophile headphone speaker-staging crossfeed (`0.0..=1.0`, default `0.0`).
    pub crossfeed: f32,
    /// 8D auto-orbit speed in Hz (`0.05..=1.5`, default `0.20`).
    pub orbit_rate_hz: f32,
    pub orbit_pattern: OrbitPattern,
    /// Keeps sub-bass (< 120 Hz) centered & punchy during spatial / 8D rotation.
    pub bass_mono: bool,
}

impl Default for SpatialConfig {
    fn default() -> Self {
        Self {
            mode: SpatialMode::Off,
            azimuth_deg: 0.0,
            width: 1.0,
            depth: 0.30,
            crossfeed: 0.0,
            orbit_rate_hz: 0.20,
            orbit_pattern: OrbitPattern::Clockwise,
            bass_mono: true,
        }
    }
}

/// Live speaker anti-feedback and karaoke shield: subtle SSB frequency shift to
/// break acoustic phase lock, adaptive multi-notch howling suppressor, non-mic
/// speaker echo cancellation (PBFDAF), and low-latency mic capture bypass.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AntiFeedbackConfig {
    pub enabled: bool,
    /// Suppression aggressiveness in `[0.0, 1.0]` (controls notch sensitivity and cut depth).
    pub strength: f32,
    /// Subtle SSB frequency shift in Hz (`0.0..=10.0`, default `4.0 Hz`) to prevent acoustic phase lock.
    pub freq_shift_hz: f32,
    /// Cancels non-mic speaker playback (backing tracks / desktop audio) bleeding into this mic.
    pub echo_cancel: bool,
    /// Bypasses the ~20 ms capture jitter cushion on this channel for tight live karaoke monitoring.
    pub low_latency_mic: bool,
}

impl Default for AntiFeedbackConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            strength: 0.75,
            freq_shift_hz: DEFAULT_ANTI_FEEDBACK_SHIFT_HZ,
            echo_cancel: true,
            low_latency_mic: true,
        }
    }
}

/// Fixed-topology real-time DSP chain attached to each channel strip.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct DspChainConfig {
    pub dsp_bypass: bool,
    pub eq: EqConfig,
    pub noise_gate: NoiseGateConfig,
    pub compressor: CompressorConfig,
    pub limiter: LimiterConfig,
    #[serde(default)]
    pub noise_suppression: NoiseSuppressionConfig,
    #[serde(default)]
    pub de_esser: DeEsserConfig,
    #[serde(default)]
    pub spatial: SpatialConfig,
    #[serde(default)]
    pub anti_feedback: AntiFeedbackConfig,
    #[serde(default)]
    pub auto_gain: AutoGainConfig,
    #[serde(default)]
    pub voice_enhancer: VoiceEnhancerConfig,
    #[serde(default)]
    pub audio_enhancer: AudioEnhancerConfig,
    #[serde(default)]
    pub sidechain_duck: SidechainDuckConfig,
}

/// Where a channel strip pulls live audio from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AudioSource {
    #[default]
    None,
    /// The OS default capture endpoint (follows default-device changes).
    DefaultInput,
    /// Everything the OS plays, minus AudTato itself (process-loopback exclude-self).
    DefaultSystemLoopback,
    InputDevice {
        device_id: String,
    },
    /// Loopback of a render endpoint (speakers, virtual cables, Wave Link outputs).
    LoopbackDevice {
        device_id: String,
    },
    /// Per-process loopback; `pid` pins one instance, otherwise resolved by name.
    Application {
        process_name: String,
        #[serde(default)]
        pid: Option<u32>,
        /// When set, Windows per-app audio policy routes this app to this isolated
        /// virtual playback device, and AudTato captures its loopback cleanly
        /// with zero doubling or bleed into System/Discord screenshare.
        #[serde(default)]
        isolated_device_id: Option<String>,
        #[serde(default)]
        isolated_device_name: Option<String>,
    },
}

impl AudioSource {
    /// Endpoint id for device-bound sources (mirrored into legacy `input_device_id`).
    pub fn device_id(&self) -> Option<&str> {
        match self {
            Self::InputDevice { device_id } | Self::LoopbackDevice { device_id } => Some(device_id),
            _ => None,
        }
    }

    /// True when an app source is routed to an isolated virtual playback endpoint.
    pub fn is_isolated(&self) -> bool {
        matches!(
            self,
            Self::Application {
                isolated_device_id: Some(id),
                ..
            } if !id.is_empty()
        )
    }
}

/// A running process that can feed an `AudioSource::Application` channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioAppInfo {
    pub pid: u32,
    pub process_name: String,
    pub display_name: String,
    pub has_active_audio_session: bool,
}

/// Live per-application Windows audio session rendering to a playback endpoint
/// (powers Voicemeeter Potato-style inline per-app volume/mute sub-mixers on virtual strips).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EndpointAppSession {
    pub endpoint_id: String,
    pub pid: u32,
    pub process_name: String,
    pub display_name: String,
    pub volume: f32,
    pub muted: bool,
    pub active: bool,
}

/// Payload for creating a new channel strip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelConfig {
    pub name: String,
    pub kind: ChannelKind,
    #[serde(default)]
    pub input_device_id: Option<String>,
    #[serde(default)]
    pub color_accent: Option<String>,
    /// Overrides `input_device_id` when present.
    #[serde(default)]
    pub source: Option<AudioSource>,
}

/// Stable id of a user-created custom mix.
pub type MixId = Uuid;

/// Stable identifier for any mix column (built-in Monitor/Stream or a dynamic custom mix).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MixColumnId {
    Monitor,
    Stream,
    Custom { id: MixId },
}

/// Custom mix flavor: `Hardware` renders to a physical endpoint, `Virtual` feeds a virtual device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MixKind {
    #[default]
    Hardware,
    Virtual,
}

/// Wave Link 2.0-style dynamic output mix beyond the fixed A1-B2 buses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomMixState {
    pub id: MixId,
    pub name: String,
    pub kind: MixKind,
    #[serde(default)]
    pub output_device_id: Option<String>,
    pub gain_db: f32,
    pub muted: bool,
    pub color_accent: String,
}

/// Partial mutation payload for a custom mix. `Some("")` clears `output_device_id`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CustomMixPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<MixKind>,
    #[serde(default)]
    pub output_device_id: Option<String>,
    #[serde(default)]
    pub gain_db: Option<f32>,
    #[serde(default)]
    pub muted: Option<bool>,
    #[serde(default)]
    pub color_accent: Option<String>,
}

/// One channel's send into a custom mix. Channels without an entry are not routed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelMixSend {
    pub mix_id: MixId,
    pub gain_db: f32,
    pub muted: bool,
    pub routed: bool,
}

/// Plugin binary format for the Wave 5B host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginFormat {
    Vst3,
    Vst2,
    Clap,
}

/// A scanned, loadable plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginDescriptor {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub format: PluginFormat,
    pub path: String,
}

/// One automatable parameter value, normalized to `[0.0, 1.0]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginParamValue {
    pub id: u32,
    pub name: String,
    pub normalized: f32,
}

/// A plugin instance inserted into a channel's FX chain (post built-in DSP).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginSlotState {
    pub slot_id: Uuid,
    pub plugin_id: String,
    pub name: String,
    pub format: PluginFormat,
    pub path: String,
    pub enabled: bool,
    #[serde(default)]
    pub parameters: Vec<PluginParamValue>,
}

impl From<PluginDescriptor> for PluginSlotState {
    fn from(d: PluginDescriptor) -> Self {
        Self {
            slot_id: Uuid::new_v4(),
            plugin_id: d.id,
            name: d.name,
            format: d.format,
            path: d.path,
            enabled: true,
            parameters: Vec::new(),
        }
    }
}

/// Partial mutation payload for an existing channel strip.
///
/// For `input_device_id`, `Some("")` clears the assigned device to `None`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ChannelPatch {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub kind: Option<ChannelKind>,
    #[serde(default)]
    pub monitor_gain_db: Option<f32>,
    #[serde(default)]
    pub stream_gain_db: Option<f32>,
    #[serde(default)]
    pub monitor_muted: Option<bool>,
    #[serde(default)]
    pub stream_muted: Option<bool>,
    #[serde(default)]
    pub linked_faders: Option<bool>,
    #[serde(default)]
    pub solo: Option<bool>,
    #[serde(default)]
    pub route_to_monitor: Option<bool>,
    #[serde(default)]
    pub route_to_stream: Option<bool>,
    #[serde(default)]
    pub input_device_id: Option<String>,
    #[serde(default)]
    pub color_accent: Option<String>,
    #[serde(default)]
    pub dsp_chain: Option<DspChainConfig>,
    /// A1/B1 entries also update `route_to_monitor`/`route_to_stream`
    /// (an explicit `route_to_*` in the same patch wins).
    #[serde(default)]
    pub bus_routes: Option<BusRoutingMatrix>,
    #[serde(default)]
    pub mono: Option<bool>,
    #[serde(default)]
    pub hidden: Option<bool>,
    #[serde(default)]
    pub intellipan: Option<IntellipanConfig>,
    /// Stores the macro config and maps comp/gate knobs onto `dsp_chain`
    /// (applied after `dsp_chain`). Use the preset endpoint to load preset EQ.
    #[serde(default)]
    pub simple_fx: Option<SimpleFxConfig>,
    /// Wins over `input_device_id` when both are present.
    #[serde(default)]
    pub source: Option<AudioSource>,
    #[serde(default)]
    pub input_mode: Option<InputChannelMode>,
    /// Pro pre-DSP input trim gain (`-24.0..=+24.0 dB`).
    #[serde(default)]
    pub input_gain_db: Option<f32>,
    /// Pro 180-degree polarity invert (`Ø`) applied pre-DSP.
    #[serde(default)]
    pub phase_invert: Option<bool>,
    /// Pro equal-power stereo balance/pan (`-1.0` full left .. `0.0` center .. `+1.0` full right).
    #[serde(default)]
    pub pan: Option<f32>,
}

/// Full runtime state of a single dual-bus mixer channel strip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelState {
    pub id: ChannelId,
    pub name: String,
    pub kind: ChannelKind,
    pub order: usize,
    pub monitor_gain_db: f32,
    pub monitor_gain_linear: f32,
    pub stream_gain_db: f32,
    pub stream_gain_linear: f32,
    pub monitor_muted: bool,
    pub stream_muted: bool,
    pub linked_faders: bool,
    pub solo: bool,
    pub route_to_monitor: bool,
    pub route_to_stream: bool,
    pub input_device_id: Option<String>,
    pub dsp_chain: DspChainConfig,
    pub color_accent: String,
    /// Invariant: `bus_routes.a1 == route_to_monitor`, `bus_routes.b1 == route_to_stream`.
    #[serde(default)]
    pub bus_routes: BusRoutingMatrix,
    /// Downmix L/R to mono before Intellipan and the DSP chain.
    #[serde(default)]
    pub mono: bool,
    /// Wave Link 2.0-style hide: UI-only, audio keeps flowing.
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub intellipan: IntellipanConfig,
    #[serde(default)]
    pub simple_fx: SimpleFxConfig,
    /// Invariant: device-bound sources mirror their id into `input_device_id`.
    #[serde(default)]
    pub source: AudioSource,
    #[serde(default)]
    pub custom_sends: Vec<ChannelMixSend>,
    #[serde(default)]
    pub plugins: Vec<PluginSlotState>,
    /// Input stereo/mono extraction (`ChannelKind::Mic` defaults to `MonoLeft`).
    #[serde(default)]
    pub input_mode: InputChannelMode,
    /// Pro pre-DSP input trim gain (`-24.0..=+24.0 dB`, `0.0` = unity).
    #[serde(default)]
    pub input_gain_db: f32,
    /// Pro 180-degree polarity invert (`Ø`) applied pre-DSP.
    #[serde(default)]
    pub phase_invert: bool,
    /// Pro equal-power stereo balance/pan (`-1.0..=+1.0`, `0.0` = center).
    #[serde(default)]
    pub pan: f32,
}

impl ChannelState {
    pub fn from_config(config: ChannelConfig, order: usize) -> Self {
        let color_accent = config
            .color_accent
            .unwrap_or_else(|| config.kind.default_accent_hex().to_owned());
        let input_device_id = config.input_device_id.filter(|id| !id.trim().is_empty());
        let input_mode = InputChannelMode::Stereo;
        let mut state = Self {
            id: ChannelId::new(),
            name: config.name.trim().to_owned(),
            kind: config.kind,
            order,
            monitor_gain_db: 0.0,
            monitor_gain_linear: 1.0,
            stream_gain_db: 0.0,
            stream_gain_linear: 1.0,
            monitor_muted: false,
            stream_muted: false,
            linked_faders: false,
            solo: false,
            route_to_monitor: true,
            route_to_stream: true,
            input_device_id,
            dsp_chain: DspChainConfig::default(),
            color_accent,
            bus_routes: BusRoutingMatrix::default(),
            mono: false,
            hidden: false,
            intellipan: IntellipanConfig::default(),
            simple_fx: SimpleFxConfig::default(),
            source: AudioSource::None,
            custom_sends: Vec::new(),
            plugins: Vec::new(),
            input_mode,
            input_gain_db: 0.0,
            phase_invert: false,
            pan: 0.0,
        };
        match config.source {
            Some(source) => state.set_source(source),
            None => state.sync_source_from_legacy(),
        }
        state
    }

    /// Sets the capture source, mirroring device-bound ids into legacy `input_device_id`.
    pub fn set_source(&mut self, source: AudioSource) {
        self.input_device_id = source.device_id().map(str::to_owned);
        self.source = source;
    }

    /// Applies a legacy `input_device_id` (empty clears to the default of the same flavor).
    pub fn set_legacy_input_device(&mut self, device_id: &str) {
        let id = device_id.trim();
        let source = match (&self.source, id.is_empty()) {
            (AudioSource::LoopbackDevice { .. }, true) => AudioSource::DefaultSystemLoopback,
            (AudioSource::LoopbackDevice { .. }, false) => AudioSource::LoopbackDevice {
                device_id: id.to_owned(),
            },
            (_, true) => AudioSource::DefaultInput,
            (_, false) => AudioSource::InputDevice {
                device_id: id.to_owned(),
            },
        };
        self.set_source(source);
    }

    /// Migrates pre-`source` JSON: a legacy `input_device_id` becomes `InputDevice`.
    pub fn sync_source_from_legacy(&mut self) {
        match (&self.source, self.input_device_id.as_deref()) {
            (AudioSource::None, Some(id)) => {
                self.source = AudioSource::InputDevice {
                    device_id: id.to_owned(),
                }
            }
            (source, _) => self.input_device_id = source.device_id().map(str::to_owned),
        }
    }

    /// Sets one bus route, keeping the legacy A1/B1 booleans in sync.
    pub fn set_route(&mut self, bus: BananaBus, on: bool) {
        self.bus_routes.set(bus, on);
        match bus {
            BananaBus::A1 => self.route_to_monitor = on,
            BananaBus::B1 => self.route_to_stream = on,
            _ => {}
        }
    }

    /// Replaces the whole routing matrix, keeping the legacy A1/B1 booleans in sync.
    pub fn set_bus_routes(&mut self, routes: BusRoutingMatrix) {
        self.bus_routes = routes;
        self.route_to_monitor = routes.a1;
        self.route_to_stream = routes.b1;
    }

    /// Re-derives A1/B1 matrix entries from the legacy booleans (legacy JSON wins).
    pub fn sync_routes_from_legacy(&mut self) {
        self.bus_routes.a1 = self.route_to_monitor;
        self.bus_routes.b1 = self.route_to_stream;
    }

    /// Recomputes cached linear gain multipliers from dB values for zero-math audio callbacks.
    pub fn sync_linear_gains(&mut self) {
        self.monitor_gain_linear = db_to_linear(self.monitor_gain_db);
        self.stream_gain_linear = db_to_linear(self.stream_gain_db);
    }

    /// True when this channel currently feeds `col` (Monitor, Stream, or a Custom Mix).
    pub fn is_routed_to_mix(&self, col: MixColumnId) -> bool {
        match col {
            MixColumnId::Monitor => self.route_to_monitor,
            MixColumnId::Stream => self.route_to_stream,
            MixColumnId::Custom { id } => {
                self.custom_sends.iter().any(|s| s.mix_id == id && s.routed)
            }
        }
    }

    /// True when this channel is both routed to `col` and muted in `col`.
    /// Unrouted mixes always report `false` so stale mute flags never show up as ghost states.
    pub fn is_muted_in_mix(&self, col: MixColumnId) -> bool {
        match col {
            MixColumnId::Monitor => self.route_to_monitor && self.monitor_muted,
            MixColumnId::Stream => self.route_to_stream && self.stream_muted,
            MixColumnId::Custom { id } => self
                .custom_sends
                .iter()
                .find(|s| s.mix_id == id)
                .is_some_and(|s| s.routed && s.muted),
        }
    }

    /// Gain in dB for `col` (defaults to `0.0 dB` for an unseen custom mix).
    pub fn mix_gain_db(&self, col: MixColumnId) -> f32 {
        match col {
            MixColumnId::Monitor => self.monitor_gain_db,
            MixColumnId::Stream => self.stream_gain_db,
            MixColumnId::Custom { id } => self
                .custom_sends
                .iter()
                .find(|s| s.mix_id == id)
                .map_or(0.0, |s| s.gain_db),
        }
    }

    /// True when this channel feeds at least one mix in `mixes`.
    pub fn has_any_routed_mix(&self, mixes: &[MixColumnId]) -> bool {
        mixes.iter().any(|&col| self.is_routed_to_mix(col))
    }

    /// True when this channel feeds at least one mix in `mixes` and every routed mix is muted.
    pub fn all_routed_muted(&self, mixes: &[MixColumnId]) -> bool {
        let mut any = false;
        for &col in mixes {
            if self.is_routed_to_mix(col) {
                any = true;
                if !self.is_muted_in_mix(col) {
                    return false;
                }
            }
        }
        any
    }

    /// Representative master fader gain (dB) across all currently routed mixes in `mixes`
    /// (highest routed send dB so ganged dragging preserves relative offsets cleanly).
    pub fn master_fader_gain_db(&self, mixes: &[MixColumnId]) -> f32 {
        let mut best: Option<f32> = None;
        for &col in mixes {
            if self.is_routed_to_mix(col) {
                let db = self.mix_gain_db(col);
                best = Some(match best {
                    Some(prev) => prev.max(db),
                    None => db,
                });
            }
        }
        best.unwrap_or(self.monitor_gain_db)
    }

    /// True when this channel has divergent per-mix trim gains (>0.15 dB apart) or a partial mute
    /// across its currently routed mixes in `mixes`. Used by Console strips to highlight the
    /// on-demand per-mix Trims button.
    pub fn has_custom_mix_offsets(&self, mixes: &[MixColumnId]) -> bool {
        let mut first_gain: Option<f32> = None;
        let mut first_muted: Option<bool> = None;
        for &col in mixes {
            if !self.is_routed_to_mix(col) {
                continue;
            }
            let db = self.mix_gain_db(col);
            let muted = self.is_muted_in_mix(col);
            if let Some(prev_db) = first_gain {
                if (db - prev_db).abs() > 0.15 {
                    return true;
                }
            } else {
                first_gain = Some(db);
            }
            if let Some(prev_m) = first_muted {
                if muted != prev_m {
                    return true;
                }
            } else {
                first_muted = Some(muted);
            }
        }
        false
    }
}

/// State of a single master output bus (Monitor or Stream).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BusState {
    pub gain_db: f32,
    pub gain_linear: f32,
    pub muted: bool,
    pub output_device_id: Option<String>,
}

impl Default for BusState {
    fn default() -> Self {
        Self {
            gain_db: 0.0,
            gain_linear: 1.0,
            muted: false,
            output_device_id: None,
        }
    }
}

impl BusState {
    pub fn sync_linear_gain(&mut self) {
        self.gain_linear = db_to_linear(self.gain_db);
    }
}

const fn default_true() -> bool {
    true
}

/// Master bus state including Wave Link's Monitor/Stream/Both audition switch
/// and Dual Physical Output (Headset/IEM + Speakers) routing.
///
/// `monitor` is Banana bus `A1` and `stream` is `B1`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MasterBusState {
    pub monitor: BusState,
    pub stream: BusState,
    /// Legacy 2-way audition bus mirror kept in sync with `audition_mode`.
    pub monitor_output_mix: OutputBus,
    /// Selects whether Monitor (`My Mix`), `Stream`, or a non-doubling union (`Both`) is auditioned.
    #[serde(default)]
    pub audition_mode: AuditionMode,
    /// When `Some(id)`, the top-bar "Listening to" selector targets that custom mix instead of a built-in bus.
    #[serde(default)]
    pub audition_custom_mix_id: Option<MixId>,
    /// Selects which physical listening output(s) play the audition mix (`Primary` A1, `Secondary` A2, or `Both`).
    #[serde(default)]
    pub dual_output_mode: DualOutputMode,
    /// When `true` (default outside Voicemeeter mode), `A2` mirrors the active audition mix per `dual_output_mode`.
    #[serde(default = "default_true")]
    pub dual_output_mirror_audition: bool,
    #[serde(default)]
    pub a2: BusState,
    #[serde(default)]
    pub a3: BusState,
    #[serde(default)]
    pub b2: BusState,
    #[serde(default)]
    pub monitor_label: Option<String>,
    #[serde(default)]
    pub stream_label: Option<String>,
    #[serde(default)]
    pub hide_monitor_mix: bool,
    #[serde(default)]
    pub hide_stream_mix: bool,
    #[serde(default)]
    pub voicemeeter_mode: bool,
    /// When enabled, protects Discord calls and game streams against mic/voice feedback
    /// and hides Discord voices during whole-screen captures (prefers Exclusive Monitor when
    /// available, or keeps Discord on direct passthrough on Shared-only headsets).
    #[serde(default)]
    pub discord_stream_safe: bool,
}

impl Default for MasterBusState {
    fn default() -> Self {
        Self {
            monitor: BusState::default(),
            stream: BusState::default(),
            monitor_output_mix: OutputBus::Monitor,
            audition_mode: AuditionMode::Monitor,
            audition_custom_mix_id: None,
            dual_output_mode: DualOutputMode::Primary,
            dual_output_mirror_audition: true,
            a2: BusState::default(),
            a3: BusState::default(),
            b2: BusState::default(),
            monitor_label: None,
            stream_label: None,
            hide_monitor_mix: false,
            hide_stream_mix: false,
            voicemeeter_mode: false,
            discord_stream_safe: false,
        }
    }
}

impl MasterBusState {
    /// Display label for the built-in Monitor bus (`"My Mix"` when unset or blank).
    pub fn monitor_display_name(&self) -> &str {
        self.monitor_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("My Mix")
    }

    /// Display label for the built-in Stream bus (`"Stream Mix"` when unset or blank).
    pub fn stream_display_name(&self) -> &str {
        self.stream_label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Stream Mix")
    }

    /// Resolves the effective audition mode while honoring direct legacy `monitor_output_mix` mutations.
    pub const fn effective_audition_mode(&self) -> AuditionMode {
        match (self.audition_mode, self.monitor_output_mix) {
            (AuditionMode::Both, _) => AuditionMode::Both,
            (AuditionMode::Stream, _) => AuditionMode::Stream,
            (AuditionMode::Monitor, OutputBus::Stream) => AuditionMode::Stream,
            (AuditionMode::Monitor, OutputBus::Monitor) => AuditionMode::Monitor,
        }
    }

    /// Resolves the effective listening target, preferring a valid `audition_custom_mix_id`
    /// over the built-in `AuditionMode`.
    pub fn effective_audition_target(&self, custom_mixes: &[CustomMixState]) -> AuditionTarget {
        if let Some(id) = self.audition_custom_mix_id {
            if custom_mixes.iter().any(|m| m.id == id) {
                return AuditionTarget::Custom { id };
            }
        }
        match self.effective_audition_mode() {
            AuditionMode::Monitor => AuditionTarget::Monitor,
            AuditionMode::Stream => AuditionTarget::Stream,
            AuditionMode::Both => AuditionTarget::Both,
        }
    }

    pub fn bus(&self, bus: BananaBus) -> &BusState {
        match bus {
            BananaBus::A1 => &self.monitor,
            BananaBus::A2 => &self.a2,
            BananaBus::A3 => &self.a3,
            BananaBus::B1 => &self.stream,
            BananaBus::B2 => &self.b2,
        }
    }

    pub fn bus_mut(&mut self, bus: BananaBus) -> &mut BusState {
        match bus {
            BananaBus::A1 => &mut self.monitor,
            BananaBus::A2 => &mut self.a2,
            BananaBus::A3 => &mut self.a3,
            BananaBus::B1 => &mut self.stream,
            BananaBus::B2 => &mut self.b2,
        }
    }
}

/// Dynamic recording tap target for the Studio Recorder (built-in buses, combined `Both`, or any Custom Mix).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecordingSource {
    Monitor,
    #[default]
    Stream,
    Both,
    Custom {
        id: MixId,
    },
}

impl From<OutputBus> for RecordingSource {
    fn from(bus: OutputBus) -> Self {
        match bus {
            OutputBus::Monitor => Self::Monitor,
            OutputBus::Stream => Self::Stream,
        }
    }
}

impl RecordingSource {
    pub const fn legacy_bus(self) -> OutputBus {
        match self {
            Self::Monitor => OutputBus::Monitor,
            Self::Stream | Self::Both | Self::Custom { .. } => OutputBus::Stream,
        }
    }
}

/// WAV sample format / bit depth supported by the Studio Recorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WavBitDepth {
    #[default]
    Pcm16,
    Pcm24,
    Float32,
}

impl WavBitDepth {
    pub const fn bits_per_sample(self) -> u16 {
        match self {
            Self::Pcm16 => 16,
            Self::Pcm24 => 24,
            Self::Float32 => 32,
        }
    }

    pub const fn bytes_per_sample(self) -> u16 {
        self.bits_per_sample() / 8
    }

    /// RIFF/WAVE `wFormatTag`: `1` = integer PCM, `3` = IEEE 32-bit float.
    pub const fn format_tag(self) -> u16 {
        match self {
            Self::Pcm16 | Self::Pcm24 => 1,
            Self::Float32 => 3,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pcm16 => "16-bit PCM",
            Self::Pcm24 => "24-bit PCM",
            Self::Float32 => "32-bit Float",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Pcm16 => "16-bit",
            Self::Pcm24 => "24-bit",
            Self::Float32 => "32f",
        }
    }
}

/// Live status of the 1-click WAV tape recorder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecorderStatus {
    pub is_recording: bool,
    pub source_bus: OutputBus,
    #[serde(default)]
    pub source: RecordingSource,
    #[serde(default)]
    pub bit_depth: WavBitDepth,
    pub sample_rate: u32,
    pub elapsed_ms: u64,
    pub frames_written: u64,
    #[serde(default)]
    pub dropped_frames: u64,
    pub active_file: Option<String>,
    pub last_file: Option<String>,
    pub recordings_dir: String,
}

impl Default for RecorderStatus {
    fn default() -> Self {
        Self {
            is_recording: false,
            source_bus: OutputBus::Stream,
            source: RecordingSource::Stream,
            bit_depth: WavBitDepth::Pcm16,
            sample_rate: DEFAULT_SAMPLE_RATE,
            elapsed_ms: 0,
            frames_written: 0,
            dropped_frames: 0,
            active_file: None,
            last_file: None,
            recordings_dir: String::new(),
        }
    }
}

/// Soundboard pad: plays a `.wav` file or a built-in synthesized sound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SoundPad {
    pub id: String,
    pub name: String,
    pub file_path: Option<String>,
    pub builtin_synth: Option<String>,
    pub color_accent: String,
    pub hotkey: Option<String>,
    pub volume_db: f32,
    pub route_to_monitor: bool,
    pub route_to_stream: bool,
    /// Optional custom output mixes (e.g., `MicFX`) this pad also fires into.
    #[serde(default)]
    pub custom_mix_ids: Vec<MixId>,
}

impl Default for SoundPad {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            file_path: None,
            builtin_synth: None,
            color_accent: "#7C5CFF".to_string(),
            hotkey: None,
            volume_db: -6.0,
            route_to_monitor: true,
            route_to_stream: true,
            custom_mix_ids: Vec::new(),
        }
    }
}

/// Built-in synth identifiers, in pad order: (synth id, display name, accent).
pub const BUILTIN_SYNTHS: [(&str, &str, &str); 6] = [
    ("chime", "Chime", "#4FC3F7"),
    ("notification", "Notification", "#81C784"),
    ("airhorn", "Airhorn", "#FF7043"),
    ("rimshot", "Rimshot", "#FFD54F"),
    ("success", "Success", "#BA68C8"),
    ("soft_whoosh", "Soft Whoosh", "#90A4AE"),
];

impl SoundPad {
    /// The six starter pads backed by synthesized 48 kHz sounds.
    pub fn builtin_pads() -> Vec<SoundPad> {
        BUILTIN_SYNTHS
            .iter()
            .map(|(synth, name, color)| SoundPad {
                id: format!("builtin-{synth}"),
                name: (*name).to_string(),
                builtin_synth: Some((*synth).to_string()),
                color_accent: (*color).to_string(),
                ..SoundPad::default()
            })
            .collect()
    }
}

/// A finished recording on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingFileInfo {
    pub file_name: String,
    pub path: String,
    pub size_bytes: u64,
    pub duration_ms: u64,
    pub modified_epoch_secs: u64,
}

/// Partial mutation payload for a master output bus.
///
/// For `output_device_id`, `Some("")` clears the assigned device to `None`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BusPatch {
    #[serde(default)]
    pub gain_db: Option<f32>,
    #[serde(default)]
    pub muted: Option<bool>,
    #[serde(default)]
    pub output_device_id: Option<String>,
    #[serde(default)]
    pub monitor_output_mix: Option<OutputBus>,
    #[serde(default)]
    pub audition_mode: Option<AuditionMode>,
    #[serde(default)]
    pub dual_output_mode: Option<DualOutputMode>,
    #[serde(default)]
    pub dual_output_mirror_audition: Option<bool>,
}

/// Audio endpoint direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioDirection {
    Input,
    Output,
}

/// Hardware or virtual WASAPI audio device descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub direction: AudioDirection,
    pub is_default: bool,
    pub is_elgato_virtual: bool,
    pub sample_rate: u32,
    pub channels: u16,
}

/// Real-time audio engine stream parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioEngineConfig {
    pub sample_rate: u32,
    pub buffer_frames: u32,
    pub exclusive_mode: bool,
    /// Uses triple-period shared buffering & wider adaptive jitter cushions for laptop codecs
    /// (Realtek/AMD ACP) and TRRS inline-mic IEMs.
    #[serde(default)]
    pub safe_buffer_mode: bool,
}

impl Default for AudioEngineConfig {
    fn default() -> Self {
        Self {
            sample_rate: DEFAULT_SAMPLE_RATE,
            buffer_frames: DEFAULT_BUFFER_FRAMES,
            exclusive_mode: false,
            safe_buffer_mode: false,
        }
    }
}

/// Runtime telemetry for the active audio backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioEngineStatus {
    pub running: bool,
    pub backend_name: String,
    pub sample_rate: u32,
    pub buffer_frames: u32,
    pub xrun_count: u64,
    #[serde(default)]
    pub exclusive_active: bool,
    #[serde(default)]
    pub output_format: String,
    /// True when at least one virtual mix (such as `MicFX`) opened in Exclusive isolation so
    /// Windows `PROCESS_LOOPBACK` (Discord Entire-Screen Share) cannot tap its audio.
    #[serde(default)]
    pub virtual_mic_isolated: bool,
}

/// Per-channel or per-bus real-time metering sample.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MeterReading {
    pub peak_left_db: f32,
    pub peak_right_db: f32,
    pub rms_left_db: f32,
    pub rms_right_db: f32,
    pub clipping: bool,
    pub gate_open: bool,
    pub comp_gain_reduction_db: f32,
    #[serde(default)]
    pub agc_gain_db: f32,
    #[serde(default)]
    pub duck_gain_reduction_db: f32,
}

impl Default for MeterReading {
    fn default() -> Self {
        Self {
            peak_left_db: MIN_GAIN_DB,
            peak_right_db: MIN_GAIN_DB,
            rms_left_db: MIN_GAIN_DB,
            rms_right_db: MIN_GAIN_DB,
            clipping: false,
            gate_open: false,
            comp_gain_reduction_db: 0.0,
            agc_gain_db: 0.0,
            duck_gain_reduction_db: 0.0,
        }
    }
}

/// Channel-scoped meter reading entry inside a `MeterSnapshot`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ChannelMeter {
    pub channel_id: ChannelId,
    pub reading: MeterReading,
}

/// Number of logarithmic FFT spectrum bands (`20 Hz` – `20 kHz`).
pub const SPECTRUM_BANDS: usize = 32;
/// Noise floor (dBFS) for the 32-band spectrum analyzer.
pub const SPECTRUM_FLOOR_DB: f32 = -72.0;

/// Zero-allocation 32-band logarithmic spectrum snapshot in dBFS (`[-72.0, 0.0]`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpectrumData {
    pub bands_db: [f32; SPECTRUM_BANDS],
    pub peaks_db: [f32; SPECTRUM_BANDS],
}

impl Default for SpectrumData {
    fn default() -> Self {
        Self {
            bands_db: [SPECTRUM_FLOOR_DB; SPECTRUM_BANDS],
            peaks_db: [SPECTRUM_FLOOR_DB; SPECTRUM_BANDS],
        }
    }
}

/// Custom-mix scoped meter reading entry inside a `MeterSnapshot`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MixMeter {
    pub mix_id: MixId,
    pub reading: MeterReading,
}

/// Bounded-rate metering snapshot published only while audio is active.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MeterSnapshot {
    pub timestamp_ms: u64,
    pub active: bool,
    pub channels: Vec<ChannelMeter>,
    pub monitor_master: MeterReading,
    pub stream_master: MeterReading,
    #[serde(default)]
    pub custom_mix_meters: Vec<MixMeter>,
    #[serde(default)]
    pub master_spectrum: SpectrumData,
    #[serde(default)]
    pub selected_spectrum: SpectrumData,
}

/// Serializable mixer configuration snapshot stored inside profiles.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MixerSnapshot {
    pub channels: Vec<ChannelState>,
    pub master: MasterBusState,
    pub engine: AudioEngineConfig,
    #[serde(default)]
    pub custom_mixes: Vec<CustomMixState>,
    #[serde(default)]
    pub mix_order: Vec<MixColumnId>,
}

/// Saved named mixer profile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub updated_at_ms: u64,
    pub snapshot: MixerSnapshot,
}

/// Lightweight metadata entry returned when listing profiles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileSummary {
    pub name: String,
    pub updated_at_ms: u64,
    pub channel_count: usize,
}

impl From<&Profile> for ProfileSummary {
    fn from(profile: &Profile) -> Self {
        Self {
            name: profile.name.clone(),
            updated_at_ms: profile.updated_at_ms,
            channel_count: profile.snapshot.channels.len(),
        }
    }
}

/// Snapshot diagnostics describing virtual sink availability, single-interface echo risk,
/// and duplicate or feedback-causing loopback bindings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RoutingDiagnostics {
    pub virtual_sink_count: usize,
    pub single_interface_mode: bool,
    pub system_isolated: bool,
    pub voicemeeter_detected: bool,
    pub recommended_system_sink_id: Option<String>,
    pub recommended_system_sink_name: Option<String>,
    pub recommended_discord_sink_name: Option<String>,
    pub unisolated_app_channels: Vec<ChannelId>,
    pub system_overlap_warning: bool,
    pub duplicate_loopback_channels: Vec<ChannelId>,
    pub output_loopback_conflicts: Vec<ChannelId>,
    #[serde(default)]
    pub discord_feedback_risk: bool,
    #[serde(default)]
    pub discord_screenshare_voice_leak_risk: bool,
    #[serde(default)]
    pub discord_stream_safe_active: bool,
    #[serde(default)]
    pub primary_exclusive_active: bool,
}

/// Summary returned by the one-click Discord Stream Safe routing helper.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DiscordStreamSafeSummary {
    pub enabled: bool,
    pub exclusive_monitor_active: bool,
    pub direct_discord_passthrough: bool,
    pub voice_channels_protected: usize,
    pub system_overlap_resolved: bool,
    pub notes: Vec<String>,
}

/// Result summary of one-click `auto_separate_apps`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AutoSeparateSummary {
    pub assigned_apps: Vec<String>,
    pub created_channels: usize,
    pub bound_existing_channels: usize,
    pub isolated_count: usize,
    pub unisolated_count: usize,
    pub skipped_already_bound: usize,
    pub system_overlap_guarded: bool,
    pub single_interface_mode: bool,
}

/// Complete live state of the AudTato mixer.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MixerState {
    pub channels: Vec<ChannelState>,
    pub master: MasterBusState,
    pub engine: AudioEngineConfig,
    pub active_profile: Option<String>,
    pub revision: u64,
    #[serde(default)]
    pub custom_mixes: Vec<CustomMixState>,
    #[serde(default)]
    pub mix_order: Vec<MixColumnId>,
    /// Channel whose live 32-band FFT spectrum is published in `MeterSnapshot::selected_spectrum`.
    #[serde(default)]
    pub selected_spectrum_channel: Option<ChannelId>,
}

impl MixerState {
    /// Returns an empty mixer state (useful for empty-state UI & unit tests).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Returns a Wave Link-inspired default studio console layout.
    pub fn default_studio() -> Self {
        use AudioSource::{DefaultInput, DefaultSystemLoopback, None as Silent};
        let presets = [
            ("System", ChannelKind::System, DefaultSystemLoopback),
            ("Game", ChannelKind::Game, Silent),
            ("Music", ChannelKind::Music, Silent),
            ("Voice Chat", ChannelKind::VoiceChat, Silent),
            ("Browser", ChannelKind::Browser, Silent),
            ("Mic", ChannelKind::Mic, DefaultInput),
        ];

        let channels = presets
            .into_iter()
            .enumerate()
            .map(|(order, (name, kind, source))| {
                let mut ch = ChannelState::from_config(
                    ChannelConfig {
                        name: name.to_owned(),
                        kind,
                        input_device_id: None,
                        color_accent: None,
                        source: Some(source),
                    },
                    order,
                );
                // Mic and System loopback route to Stream (B1) only by default:
                // Mic avoids self-monitoring echo, and System avoids doubling
                // Windows default speaker audio back into the same speakers.
                if matches!(kind, ChannelKind::Mic | ChannelKind::System) {
                    ch.set_route(BananaBus::A1, false);
                }
                ch
            })
            .collect();

        Self {
            channels,
            master: MasterBusState::default(),
            engine: AudioEngineConfig::default(),
            active_profile: None,
            revision: 0,
            custom_mixes: Vec::new(),
            mix_order: Vec::new(),
            selected_spectrum_channel: None,
        }
    }

    /// Builds a Voicemeeter Potato console layout (`A1`–`A5`, `B1`–`B3`, hardware + VAIO strips)
    /// matched cleanly against `devices` with zero duplicate output/loopback assignments.
    pub fn voicemeeter_potato_preset(devices: &[AudioDeviceInfo]) -> Self {
        use crate::audio::app_routing::{detect_virtual_sink_summary, is_virtual_endpoint};
        use crate::domain::voicemeeter_import::match_voicemeeter_vaio_output;

        let a1_id = devices
            .iter()
            .find(|d| {
                d.direction == AudioDirection::Output && d.is_default && !is_virtual_endpoint(d)
            })
            .or_else(|| {
                devices
                    .iter()
                    .find(|d| d.direction == AudioDirection::Output && !is_virtual_endpoint(d))
            })
            .map(|d| d.id.clone());

        let mut used_device_ids: HashSet<String> = HashSet::new();
        if let Some(id) = &a1_id {
            used_device_ids.insert(id.clone());
        }

        let mut claim_vaio = |slot: usize| -> Option<String> {
            let dev = match_voicemeeter_vaio_output(slot, devices, &used_device_ids)?;
            used_device_ids.insert(dev.id.clone());
            Some(dev.id.clone())
        };
        let vaio_id = claim_vaio(1);
        let vaio_aux_id = claim_vaio(2);
        let vaio3_id = claim_vaio(3);

        let sinks = detect_virtual_sink_summary(devices);
        let b1_id = sinks
            .recommended_discord_output
            .and_then(|(dev, _)| (!used_device_ids.contains(&dev.id)).then_some(dev.id));
        if let Some(id) = &b1_id {
            used_device_ids.insert(id.clone());
        }

        let default_output_id = devices
            .iter()
            .find(|d| d.direction == AudioDirection::Output && d.is_default)
            .map(|d| d.id.as_str());
        let system_isolated = default_output_id.is_some_and(|def_id| {
            let eff_a1 = a1_id.as_deref().or(Some(def_id));
            eff_a1 != Some(def_id) && b1_id.as_deref() != Some(def_id)
        });

        let (sys_source, sys_a1) = match vaio_id {
            Some(device_id) => (AudioSource::LoopbackDevice { device_id }, true),
            None => (AudioSource::DefaultSystemLoopback, system_isolated),
        };
        let vaio_aux_source = vaio_aux_id
            .map(|device_id| AudioSource::LoopbackDevice { device_id })
            .unwrap_or(AudioSource::None);
        let vaio3_source = vaio3_id
            .map(|device_id| AudioSource::LoopbackDevice { device_id })
            .unwrap_or(AudioSource::None);

        let strips = [
            (
                "Mic 1",
                ChannelKind::Mic,
                AudioSource::DefaultInput,
                false,
                true,
            ),
            (
                "HW Input 2",
                ChannelKind::Aux,
                AudioSource::None,
                false,
                false,
            ),
            (
                "HW Input 3",
                ChannelKind::Aux,
                AudioSource::None,
                false,
                false,
            ),
            (
                "VAIO · System",
                ChannelKind::System,
                sys_source,
                sys_a1,
                true,
            ),
            (
                "VAIO Aux · Voice",
                ChannelKind::VoiceChat,
                vaio_aux_source,
                true,
                true,
            ),
            (
                "VAIO 3 · Music",
                ChannelKind::Music,
                vaio3_source,
                true,
                true,
            ),
        ];
        let channels = strips
            .into_iter()
            .enumerate()
            .map(|(order, (name, kind, source, a1, b1))| {
                let mut ch = ChannelState::from_config(
                    ChannelConfig {
                        name: name.to_owned(),
                        kind,
                        input_device_id: None,
                        color_accent: None,
                        source: Some(source),
                    },
                    order,
                );
                ch.set_route(BananaBus::A1, a1);
                ch.set_route(BananaBus::B1, b1);
                ch
            })
            .collect();

        let custom_mixes: Vec<CustomMixState> = [
            ("A2", MixKind::Hardware, "#38BDF8"),
            ("A3", MixKind::Hardware, "#A855F7"),
            ("A4", MixKind::Hardware, "#F97316"),
            ("A5", MixKind::Hardware, "#8B5CF6"),
            ("B2", MixKind::Virtual, "#14B8A6"),
            ("B3", MixKind::Virtual, "#10B981"),
        ]
        .into_iter()
        .map(|(name, kind, color_accent)| CustomMixState {
            id: Uuid::new_v4(),
            name: name.to_owned(),
            kind,
            output_device_id: None,
            gain_db: 0.0,
            muted: false,
            color_accent: color_accent.to_owned(),
        })
        .collect();

        let mix_order = vec![
            MixColumnId::Monitor,
            MixColumnId::Custom {
                id: custom_mixes[0].id,
            },
            MixColumnId::Custom {
                id: custom_mixes[1].id,
            },
            MixColumnId::Custom {
                id: custom_mixes[2].id,
            },
            MixColumnId::Custom {
                id: custom_mixes[3].id,
            },
            MixColumnId::Stream,
            MixColumnId::Custom {
                id: custom_mixes[4].id,
            },
            MixColumnId::Custom {
                id: custom_mixes[5].id,
            },
        ];

        Self {
            channels,
            master: MasterBusState {
                monitor: BusState {
                    output_device_id: a1_id,
                    ..BusState::default()
                },
                stream: BusState {
                    output_device_id: b1_id,
                    ..BusState::default()
                },
                voicemeeter_mode: true,
                dual_output_mirror_audition: false,
                monitor_label: Some("A1".to_owned()),
                stream_label: Some("B1".to_owned()),
                ..MasterBusState::default()
            },
            engine: AudioEngineConfig::default(),
            active_profile: None,
            revision: 0,
            custom_mixes,
            mix_order,
            selected_spectrum_channel: None,
        }
    }

    /// True when B1 (Stream) explicitly targets the same output device as A1 (Monitor),
    /// which risks Discord screenshare mic echo or speaker feedback.
    pub fn monitor_and_stream_share_device(&self, default_output_id: Option<&str>) -> bool {
        let Some(b1) = self
            .master
            .stream
            .output_device_id
            .as_deref()
            .filter(|s| !s.is_empty())
        else {
            return false;
        };
        let a1 = self
            .master
            .monitor
            .output_device_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .or(default_output_id);
        a1 == Some(b1)
    }

    /// Number of currently visible mix columns across built-in Monitor/Stream and `custom_mixes`.
    pub fn visible_mix_count(&self) -> usize {
        usize::from(!self.master.hide_monitor_mix)
            + usize::from(!self.master.hide_stream_mix)
            + self.custom_mixes.len()
    }

    /// Visible mix columns in user-configured order: respects `mix_order`, skips hidden built-ins
    /// and deleted custom mixes, and appends any unlisted visible mixes in default order.
    pub fn ordered_visible_mix_columns(&self) -> Vec<MixColumnId> {
        let mut defaults = Vec::with_capacity(self.custom_mixes.len() + 2);
        if !self.master.hide_monitor_mix {
            defaults.push(MixColumnId::Monitor);
        }
        if !self.master.hide_stream_mix {
            defaults.push(MixColumnId::Stream);
        }
        defaults.extend(
            self.custom_mixes
                .iter()
                .map(|m| MixColumnId::Custom { id: m.id }),
        );

        let mut ordered = Vec::with_capacity(defaults.len());
        for &col in &self.mix_order {
            if defaults.contains(&col) && !ordered.contains(&col) {
                ordered.push(col);
            }
        }
        for col in defaults {
            if !ordered.contains(&col) {
                ordered.push(col);
            }
        }
        ordered
    }

    pub fn to_snapshot(&self) -> MixerSnapshot {
        MixerSnapshot {
            channels: self.channels.clone(),
            master: self.master.clone(),
            engine: self.engine,
            custom_mixes: self.custom_mixes.clone(),
            mix_order: self.mix_order.clone(),
        }
    }
}

/// Event-driven domain notifications consumed by GPUI views and WebSocket clients.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MixerEvent {
    StateUpdated {
        revision: u64,
        state: Box<MixerState>,
    },
    ChannelCreated {
        revision: u64,
        channel: Box<ChannelState>,
    },
    ChannelUpdated {
        revision: u64,
        channel: Box<ChannelState>,
    },
    ChannelDeleted {
        revision: u64,
        channel_id: ChannelId,
    },
    ChannelsReordered {
        revision: u64,
        order: Vec<ChannelId>,
    },
    MasterUpdated {
        revision: u64,
        master: Box<MasterBusState>,
    },
    DevicesChanged {
        devices: Vec<AudioDeviceInfo>,
    },
    ProfileActivated {
        revision: u64,
        name: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommended_mic_input_mode_defaults_to_stereo_for_general_users() {
        assert_eq!(
            recommended_mic_input_mode(Some("Microphone Array (AMD Audio Device)"), 2),
            InputChannelMode::Stereo
        );
        assert_eq!(
            recommended_mic_input_mode(Some("Headset Microphone (HyperX Cloud II)"), 1),
            InputChannelMode::Stereo
        );
        assert_eq!(
            recommended_mic_input_mode(Some("Microphone (Elgato Wave:3)"), 2),
            InputChannelMode::Stereo
        );
        assert_eq!(
            recommended_mic_input_mode(Some("Analogue 1 + 2 (Focusrite USB Audio)"), 2),
            InputChannelMode::MonoLeft
        );
        assert_eq!(
            recommended_mic_input_mode(Some("PreSonus AudioBox USB 96"), 2),
            InputChannelMode::MonoLeft
        );
        // Even an XLR interface with 1 reported channel stays Stereo (nothing to split).
        assert_eq!(
            recommended_mic_input_mode(Some("Focusrite USB Audio"), 1),
            InputChannelMode::Stereo
        );
    }
}
