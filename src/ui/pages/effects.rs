//! Effects & Plugins page: Channel Selector strip, Elgato-style 8-Band Visual Equalizer
//! (live `gpui::canvas` magnitude curve via `crate::dsp::evaluate_eq_response_db`), Voice &
//! Dynamics chain (RNNoise, De-Esser, Gate, Compressor + live GR, Limiter, 2D Intellipan),
//! and Native VST3 / VST2 / CLAP Plugin Rack.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    bounds, canvas, div, fill, point, prelude::*, px, relative, size, Bounds, Context, Div,
    ElementId, FontWeight, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, PathBuilder,
    Pixels, Point, Stateful,
};

use crate::domain::models::{
    AudioEnhancerPreset, AudioSource, ChannelId, ChannelKind, ChannelState, EqBandKind, EqConfig,
    EqPreset, InputChannelMode, OrbitPattern, PluginDescriptor, PluginFormat, PluginSlotState,
    SpatialConfig, SpatialMode, SpatialPreset, VoicePreset, DEFAULT_ANTI_FEEDBACK_SHIFT_HZ,
    EQ_BAND_COUNT, MAX_AGC_BOOST_DB, MAX_AGC_CUT_DB, MAX_AGC_FLOOR_DB, MAX_AGC_TARGET_LUFS,
    MAX_ANTI_FEEDBACK_SHIFT_HZ, MAX_COMP_KNEE_DB, MAX_COMP_MAKEUP_DB, MAX_COMP_RATIO,
    MAX_COMP_THRESHOLD_DB, MAX_DUCK_ATTACK_MS, MAX_DUCK_DEPTH_DB, MAX_DUCK_RELEASE_MS,
    MAX_DUCK_THRESHOLD_DB, MAX_EQ_FREQ_HZ, MAX_EQ_GAIN_DB, MAX_EQ_Q, MAX_GATE_HYSTERESIS_DB,
    MAX_GATE_RANGE_DB, MAX_GATE_RELEASE_MS, MAX_GATE_THRESHOLD_DB, MAX_LIMITER_CEILING_DB,
    MAX_SPATIAL_AZIMUTH_DEG, MAX_SPATIAL_CROSSFEED, MAX_SPATIAL_DEPTH, MAX_SPATIAL_ORBIT_RATE_HZ,
    MAX_SPATIAL_WIDTH, MIN_AGC_FLOOR_DB, MIN_AGC_TARGET_LUFS, MIN_ANTI_FEEDBACK_SHIFT_HZ,
    MIN_COMP_KNEE_DB, MIN_COMP_MAKEUP_DB, MIN_COMP_RATIO, MIN_COMP_THRESHOLD_DB,
    MIN_DUCK_ATTACK_MS, MIN_DUCK_DEPTH_DB, MIN_DUCK_RELEASE_MS, MIN_DUCK_THRESHOLD_DB,
    MIN_EQ_FREQ_HZ, MIN_EQ_GAIN_DB, MIN_EQ_Q, MIN_GATE_HYSTERESIS_DB, MIN_GATE_RANGE_DB,
    MIN_GATE_RELEASE_MS, MIN_GATE_THRESHOLD_DB, MIN_LIMITER_CEILING_DB, MIN_SPATIAL_AZIMUTH_DEG,
    MIN_SPATIAL_CROSSFEED, MIN_SPATIAL_DEPTH, MIN_SPATIAL_ORBIT_RATE_HZ, MIN_SPATIAL_WIDTH,
};
use crate::dsp::evaluate_eq_response_db;
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{
    button, danger_icon_button, drag_badge_view, gated_skeleton_rows, segmented, segmented_compact,
    switch, text_input, toggle_pill, DragPluginSlot, TextFieldId, ViewAction,
};
use crate::ui::design::icons::{
    icon, EQ_BANDS, FOLDER, GLOBE, GRIP_VERTICAL, MICROPHONE, PLUG, PLUS, REFRESH, SEARCH, SLIDERS,
    SPARKLES, TRASH,
};
use crate::ui::design::theme::{alpha, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_BODY, TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE,
    TEXT_SECTION,
};
use crate::ui::model::{
    format_db, format_hz, format_ratio, hz_to_ratio, range_to_ratio, ratio_to_hz,
};
use crate::ui::overlays::fx_sheet::{next_hz, next_linear, param_slider_row};
use crate::ui::pages::{page_column, page_scaffold};
use crate::ui::state::{clamp_scroll_y, MixerView};

const EQ_MIN_DB: f32 = -18.0;
const EQ_MAX_DB: f32 = 18.0;
const EQ_CURVE_POINTS: usize = 96;
const EQ_GRID_HZ: [f32; 8] = [
    50.0, 100.0, 250.0, 500.0, 1_000.0, 2_000.0, 5_000.0, 10_000.0,
];
const EQ_GRID_DB: [f32; 5] = [-12.0, -6.0, 0.0, 6.0, 12.0];
const EQ_DEFAULT_HZ: [f32; EQ_BAND_COUNT] = [
    60.0, 150.0, 350.0, 800.0, 1_800.0, 4_000.0, 8_000.0, 14_000.0,
];

const HPF_MIN_HZ: f32 = 20.0;
const HPF_MAX_HZ: f32 = 500.0;
const DEESSER_MIN_HZ: f32 = 2_000.0;
const DEESSER_MAX_HZ: f32 = 16_000.0;
const DEESSER_MIN_TH_DB: f32 = -60.0;
const DEESSER_MAX_TH_DB: f32 = 0.0;
const DEESSER_MIN_RANGE_DB: f32 = 0.0;
const DEESSER_MAX_RANGE_DB: f32 = 24.0;
const SPATIAL_RADAR_PX: f32 = 216.0;
const SPATIAL_OUTER_RING_FRAC: f32 = 0.41;

/// Plain-English display label for each of the 7 spatial / 8D staging presets.
pub(crate) const fn spatial_preset_label(preset: SpatialPreset) -> &'static str {
    match preset {
        SpatialPreset::Off => "Off",
        SpatialPreset::AudiophileCrossfeed => "Audiophile Crossfeed",
        SpatialPreset::ConcertHall3D => "Concert Hall 3D",
        SpatialPreset::WideCinema => "Wide Cinema",
        SpatialPreset::Orbit8DSlow => "8D Slow Orbit",
        SpatialPreset::Orbit8DClub => "8D Club Spin",
        SpatialPreset::BinauralGaming => "Binaural Gaming",
    }
}

pub(crate) fn format_azimuth_deg(deg: f32) -> String {
    if !deg.is_finite() || deg.abs() < 0.5 {
        "0° Front".to_owned()
    } else if deg.abs() >= 179.5 {
        "180° Back".to_owned()
    } else if deg > 0.0 {
        format!("+{deg:.0}° R")
    } else {
        format!("{deg:.0}° L")
    }
}

/// Maps a pointer coordinate inside the 360° Soundstage Radar to `(azimuth_deg, depth)`.
/// `0°` is Front (top), `+90°` is Right, `-90°` is Left, `±180°` is Back (bottom).
pub(crate) fn spatial_radar_point_to_azimuth_depth(
    rel_x: f32,
    rel_y: f32,
    w: f32,
    h: f32,
) -> (f32, f32) {
    if !(w > 2.0 && h > 2.0) || !rel_x.is_finite() || !rel_y.is_finite() {
        return (0.0, 0.30);
    }
    let cx = w * 0.5;
    let cy = h * 0.5;
    let max_r = (w.min(h) * SPATIAL_OUTER_RING_FRAC).max(1.0);
    let dx = rel_x - cx;
    let dy = rel_y - cy;
    let dist = (dx * dx + dy * dy).sqrt();
    let mut az = if dist < 1.0 {
        0.0
    } else {
        dx.atan2(-dy).to_degrees().round()
    };
    if az == -0.0 {
        az = 0.0;
    }
    az = az.clamp(MIN_SPATIAL_AZIMUTH_DEG, MAX_SPATIAL_AZIMUTH_DEG);
    let depth = ((dist / max_r) * 100.0)
        .round()
        .clamp(MIN_SPATIAL_DEPTH * 100.0, MAX_SPATIAL_DEPTH * 100.0)
        / 100.0;
    (az, depth)
}

/// Maps `(azimuth_deg, depth)` back to normalized `(nx, ny)` radar coordinates in `[0, 1]`.
pub(crate) fn spatial_azimuth_depth_to_radar_norm(azimuth_deg: f32, depth: f32) -> (f32, f32) {
    let rad = if azimuth_deg.is_finite() {
        azimuth_deg.to_radians()
    } else {
        0.0
    };
    let r = if depth.is_finite() {
        depth.clamp(0.0, 1.0) * SPATIAL_OUTER_RING_FRAC
    } else {
        0.0
    };
    (
        (0.5 + r * rad.sin()).clamp(0.05, 0.95),
        (0.5 - r * rad.cos()).clamp(0.05, 0.95),
    )
}

/// Paints a smooth stroked vector circle onto the GPUI canvas.
fn paint_radar_circle(
    cx: f32,
    cy: f32,
    radius: f32,
    stroke_px: f32,
    color: gpui::Hsla,
    window: &mut gpui::Window,
) {
    const SEGMENTS: usize = 64;
    let mut pb = PathBuilder::stroke(px(stroke_px));
    for i in 0..=SEGMENTS {
        let a = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let pt = point(px(cx + radius * a.cos()), px(cy + radius * a.sin()));
        if i == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// Paints a smooth filled vector circle onto the GPUI canvas.
fn paint_radar_disc(cx: f32, cy: f32, radius: f32, color: gpui::Hsla, window: &mut gpui::Window) {
    const SEGMENTS: usize = 36;
    let mut pb = PathBuilder::fill();
    for i in 0..SEGMENTS {
        let a = (i as f32 / SEGMENTS as f32) * std::f32::consts::TAU;
        let pt = point(px(cx + radius * a.cos()), px(cy + radius * a.sin()));
        if i == 0 {
            pb.move_to(pt);
        } else {
            pb.line_to(pt);
        }
    }
    pb.close();
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// Quick 8-band EQ presets shown directly above the curve graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuickEqPreset {
    Flat,
    VoicePresence,
    PodcastWarm,
    BroadcastCrisp,
    DeMud,
    FpsFootsteps,
}

impl QuickEqPreset {
    const ALL: [(Self, &'static str); 6] = [
        (Self::Flat, "Flat"),
        (Self::VoicePresence, "Voice Presence"),
        (Self::PodcastWarm, "Podcast Warm"),
        (Self::BroadcastCrisp, "Broadcast Crisp"),
        (Self::DeMud, "De-Mud"),
        (Self::FpsFootsteps, "FPS Footsteps"),
    ];

    pub(crate) fn to_eq_config(self) -> EqConfig {
        match self {
            Self::Flat => EqPreset::Flat.to_eq_config(),
            Self::VoicePresence => EqPreset::VoiceClarity.to_eq_config(),
            Self::PodcastWarm => EqPreset::Podcast.to_eq_config(),
            Self::BroadcastCrisp => EqPreset::BroadcastWarmth.to_eq_config(),
            Self::FpsFootsteps => EqPreset::FpsFootsteps.to_eq_config(),
            Self::DeMud => {
                let mut eq = EqConfig {
                    enabled: true,
                    ..EqConfig::default()
                };
                eq.high_pass.enabled = true;
                eq.high_pass.freq_hz = 85.0;
                let gains = [-1.5, -2.5, -4.0, -1.5, 0.5, 1.5, 0.5, 0.0];
                for (band, gain) in eq.bands.iter_mut().zip(gains) {
                    band.gain_db = gain;
                }
                eq
            }
        }
    }
}

/// Seven 1-click Voice Chain presets mapped onto domain `VoicePreset`.
const EFFECTS_VOICE_PRESETS: [(VoicePreset, &str); 7] = [
    (VoicePreset::Natural, "Clean"),
    (VoicePreset::StudioAutoLevel, "Auto-Level"),
    (VoicePreset::PodcastWarm, "Podcast"),
    (VoicePreset::Broadcast, "Broadcast"),
    (VoicePreset::GamingComms, "Gaming Comms"),
    (VoicePreset::QuietRoom, "Streaming"),
    (VoicePreset::CrispClear, "Voice Clarity"),
];

/// Format filter for the `+ Add Plugin` catalog picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PluginFormatFilter {
    #[default]
    All,
    Vst3,
    Vst2,
    Clap,
}

impl PluginFormatFilter {
    const ALL: [(Self, &'static str); 4] = [
        (Self::All, "All"),
        (Self::Vst3, "VST3"),
        (Self::Vst2, "VST2"),
        (Self::Clap, "CLAP"),
    ];

    pub(crate) fn matches(self, fmt: PluginFormat) -> bool {
        match self {
            Self::All => true,
            Self::Vst3 => fmt == PluginFormat::Vst3,
            Self::Vst2 => fmt == PluginFormat::Vst2,
            Self::Clap => fmt == PluginFormat::Clap,
        }
    }
}

pub(crate) fn filter_plugin_catalog<'a>(
    catalog: &'a [PluginDescriptor],
    query: &str,
    format: PluginFormatFilter,
) -> Vec<&'a PluginDescriptor> {
    let q = query.trim().to_ascii_lowercase();
    catalog
        .iter()
        .filter(|p| {
            format.matches(p.format)
                && (q.is_empty()
                    || p.name.to_ascii_lowercase().contains(&q)
                    || p.vendor.to_ascii_lowercase().contains(&q))
        })
        .collect()
}

pub(crate) fn eq_freq_to_norm_x(freq_hz: f32) -> f32 {
    hz_to_ratio(freq_hz, MIN_EQ_FREQ_HZ, MAX_EQ_FREQ_HZ)
}

pub(crate) fn eq_db_to_norm_y(db: f32) -> f32 {
    1.0 - range_to_ratio(db.clamp(EQ_MIN_DB, EQ_MAX_DB), EQ_MIN_DB, EQ_MAX_DB)
}

pub(crate) fn eq_point_to_freq_gain(rel_x: f32, rel_y: f32, w: f32, h: f32) -> (f32, f32) {
    if !(w > 1.0 && h > 1.0) || !rel_x.is_finite() || !rel_y.is_finite() {
        return (1_000.0, 0.0);
    }
    let rx = (rel_x / w).clamp(0.0, 1.0);
    let ry = (rel_y / h).clamp(0.0, 1.0);
    let freq = ratio_to_hz(rx, MIN_EQ_FREQ_HZ, MAX_EQ_FREQ_HZ);
    let raw_db = EQ_MAX_DB - ry * (EQ_MAX_DB - EQ_MIN_DB);
    let db = ((raw_db * 2.0).round() / 2.0).clamp(EQ_MIN_DB, EQ_MAX_DB);
    (freq, db)
}

pub(crate) fn nearest_eq_band(eq: &EqConfig, norm_x: f32, norm_y: f32) -> usize {
    let mut best = 0;
    let mut best_d2 = f32::INFINITY;
    for (idx, band) in eq.bands.iter().enumerate() {
        let dx = eq_freq_to_norm_x(band.freq_hz) - norm_x;
        let dy = eq_db_to_norm_y(band.gain_db) - norm_y;
        let d2 = dx * dx + dy * dy;
        if d2 < best_d2 {
            best_d2 = d2;
            best = idx;
        }
    }
    best
}

fn active_fx_stage_count(ch: &ChannelState) -> usize {
    let d = &ch.dsp_chain;
    if d.dsp_bypass {
        return ch.plugins.iter().filter(|p| p.enabled).count();
    }
    let built_in = [
        d.eq.enabled || d.eq.high_pass.enabled,
        d.auto_gain.enabled,
        d.voice_enhancer.enabled,
        d.noise_suppression.enabled,
        d.de_esser.enabled,
        d.noise_gate.enabled,
        d.compressor.enabled,
        d.audio_enhancer.enabled,
        d.sidechain_duck.enabled,
        d.limiter.enabled,
        d.spatial.mode != SpatialMode::Off,
        ch.intellipan.enabled,
    ]
    .into_iter()
    .filter(|on| *on)
    .count();
    built_in + ch.plugins.iter().filter(|p| p.enabled).count()
}

pub(crate) fn format_pill(fmt: PluginFormat, p: &Palette) -> Div {
    let (label, tint) = match fmt {
        PluginFormat::Vst3 => ("VST3", p.accent),
        PluginFormat::Vst2 => ("VST2", p.warn),
        PluginFormat::Clap => ("CLAP", p.success),
    };
    div()
        .px(px(6.0))
        .h(px(18.0))
        .flex_none()
        .flex()
        .items_center()
        .rounded(px(RADIUS_PILL))
        .bg(alpha(tint, 0.16))
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(tint)
        .child(label)
}

/// True for microphones or hardware input channels where channel mode selection applies.
pub(crate) fn is_hardware_input_channel(ch: &ChannelState) -> bool {
    ch.kind == ChannelKind::Mic
        || matches!(
            ch.source,
            AudioSource::DefaultInput | AudioSource::InputDevice { .. }
        )
}

/// Shared `Input Channel` segmented selector (`Stereo | Left (Ch 1) | Right (Ch 2) | Mono Sum`).
pub(crate) fn render_input_mode_selector(
    ch: &ChannelState,
    seg_id: &'static str,
    p: &Palette,
    cx: &mut Context<MixerView>,
) -> Div {
    let id = ch.id;
    let cur = ch.input_mode;
    let make_action = |mode: InputChannelMode| -> ViewAction {
        Rc::new(move |v, cx| v.set_channel_input_mode(id, mode, cx))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(icon(MICROPHONE, 14.0, p.accent))
                        .child(
                            div()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Input Channel"),
                        ),
                )
                .child(segmented(
                    seg_id,
                    vec![
                        (
                            "Stereo".into(),
                            cur == InputChannelMode::Stereo,
                            make_action(InputChannelMode::Stereo),
                        ),
                        (
                            "Left (Ch 1)".into(),
                            cur == InputChannelMode::MonoLeft,
                            make_action(InputChannelMode::MonoLeft),
                        ),
                        (
                            "Right (Ch 2)".into(),
                            cur == InputChannelMode::MonoRight,
                            make_action(InputChannelMode::MonoRight),
                        ),
                        (
                            "Mono Sum".into(),
                            cur == InputChannelMode::MonoSum,
                            make_action(InputChannelMode::MonoSum),
                        ),
                    ],
                    p,
                    cx,
                )),
        )
        .child(
            div()
                .text_size(px(TEXT_CAPTION))
                .text_color(p.text_muted)
                .child("Most headset, laptop, and USB mics use Stereo. For 2-channel XLR audio interfaces, pick Left (Ch 1) or Right (Ch 2) to mute the unused input."),
        )
}

fn fx_card(p: &Palette) -> Div {
    div()
        .p(px(18.0))
        .rounded(px(RADIUS_CARD))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .gap(px(10.0))
}

impl MixerView {
    pub(crate) fn active_effects_channel(&self) -> Option<&ChannelState> {
        self.effects_channel
            .and_then(|id| self.channel(id))
            .or_else(|| self.selected_channel.and_then(|id| self.channel(id)))
            .or_else(|| self.state.channels.first())
    }

    pub(crate) fn render_effects_page(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let Some(ch) = self.active_effects_channel().cloned() else {
            return div()
                .id("effects-page-empty")
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.text_secondary)
                .child("Create a channel in Mixer to configure Effects & Plugins.");
        };

        let id = ch.id;
        let fx_on = !ch.dsp_chain.dsp_bypass;

        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .size(px(38.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(RADIUS_CARD))
                            .bg(p.accent_subtle)
                            .child(icon(EQ_BANDS, 20.0, p.accent)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_PAGE_TITLE))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("Effects & Plugins · {}", ch.name)),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .text_color(p.text_secondary)
                                    .child("8-band parametric EQ, RNNoise, dynamics, Intellipan, and native VST3/VST2/CLAP rack"),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if fx_on { p.text_primary } else { p.text_muted })
                            .child(if fx_on { "DSP Active" } else { "DSP Bypassed" }),
                    )
                    .child(switch(
                        "eff-master-sw",
                        fx_on,
                        p.accent,
                        &p,
                        cx,
                        move |view, cx| view.toggle_fx_bypass(id, cx),
                    )),
            );

        let channel_strip = self.render_effects_channel_selector(id, &p, cx);
        let input_mode_card = is_hardware_input_channel(&ch)
            .then(|| fx_card(&p).child(render_input_mode_selector(&ch, "eff-in-mode", &p, cx)));

        page_scaffold(
            "effects-page",
            page_column()
                .child(header)
                .child(channel_strip)
                .children(input_mode_card)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(22.0))
                        .when(!fx_on, |d| d.opacity(0.62))
                        .child(self.render_visual_eq_card(&ch, &p, cx))
                        .child(self.render_voice_and_dynamics(&ch, &p, cx))
                        .child(self.render_spatial_audio_card(&ch, &p, cx)),
                )
                .child(self.render_plugin_rack_card(&ch, &p, cx)),
        )
    }

    fn render_effects_channel_selector(
        &self,
        active_id: ChannelId,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut row = div()
            .id("eff-ch-strip")
            .w_full()
            .overflow_x_scroll()
            .flex()
            .flex_row()
            .gap(px(8.0))
            .pb(px(2.0));

        for ch in &self.state.channels {
            let cid = ch.id;
            let active = cid == active_id;
            let count = active_fx_stage_count(ch);
            row = row.child(
                div()
                    .id(ElementId::Name(format!("eff-ch-{}", cid.0).into()))
                    .flex_none()
                    .h(px(40.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(RADIUS_CONTROL + 2.0))
                    .bg(if active {
                        alpha(p.accent, 0.16)
                    } else {
                        p.bg_surface
                    })
                    .border_1()
                    .border_color(if active { p.accent } else { p.border_subtle })
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(if active {
                            alpha(p.accent, 0.2)
                        } else {
                            p.bg_hover
                        })
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.select_effects_channel(cid, cx);
                    }))
                    .child(channel_avatar(ch, 26.0, p))
                    .child(
                        div()
                            .max_w(px(120.0))
                            .truncate()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active {
                                p.text_primary
                            } else {
                                p.text_secondary
                            })
                            .child(ch.name.clone()),
                    )
                    .when(count > 0, |d| {
                        d.child(
                            div()
                                .px(px(6.0))
                                .h(px(18.0))
                                .flex()
                                .items_center()
                                .rounded(px(RADIUS_PILL))
                                .bg(if active { p.accent } else { p.bg_elevated })
                                .text_size(px(10.0))
                                .font_family(MONO_FONT_FAMILY)
                                .font_features(tabular_nums())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if active { p.white } else { p.text_secondary })
                                .child(format!("{count} FX")),
                        )
                    }),
            );
        }
        row
    }

    fn render_visual_eq_card(&self, ch: &ChannelState, p: &Palette, cx: &mut Context<Self>) -> Div {
        let id = ch.id;
        let eq = ch.dsp_chain.eq;
        let sr = self.engine_status.sample_rate.max(44_100);
        let sel_band = self.selected_eq_band.min(EQ_BAND_COUNT - 1);
        let band = eq.bands[sel_band];

        // Quick EQ preset pills
        let mut preset_row = div().flex().flex_wrap().items_center().gap(px(6.0));
        for (preset, label) in QuickEqPreset::ALL {
            preset_row = preset_row.child(
                button(
                    ElementId::Name(format!("eq-pre-{preset:?}").into()),
                    None,
                    label,
                    p,
                )
                .h(px(24.0))
                .px(px(9.0))
                .text_size(px(TEXT_CAPTION))
                .on_click(cx.listener(move |view, _, _, cx| {
                    let target = preset.to_eq_config();
                    view.mutate_channel_dsp(id, |d| d.eq = target, cx);
                })),
            );
        }

        // Interactive 8-Band Frequency Response Canvas (20 Hz..20 kHz log, -18..+18 dB)
        let canvas_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let (b_down, b_move, b_paint) = (
            canvas_bounds.clone(),
            canvas_bounds.clone(),
            canvas_bounds.clone(),
        );
        let eq_for_paint = eq;
        let p_paint = *p;
        let spectrum_backdrop = self.meter_cache.eq_spectrum_backdrop.clone();

        let graph = div()
            .id("eq-curve-canvas")
            .relative()
            .w_full()
            .h(px(210.0))
            .rounded(px(RADIUS_CONTROL + 2.0))
            .bg(p.bg_inset)
            .border_1()
            .border_color(if eq.enabled {
                alpha(p.accent, 0.35)
            } else {
                p.border_subtle
            })
            .overflow_hidden()
            .cursor_pointer()
            .child(div().absolute().inset_0().child(spectrum_backdrop))
            .child(
                canvas(
                    move |b, _, _| {
                        b_paint.set(b);
                        b
                    },
                    move |b, _, window, _| {
                        let w = f32::from(b.size.width).max(1.0);
                        let h = f32::from(b.size.height).max(1.0);
                        let ox = f32::from(b.origin.x);
                        let oy = f32::from(b.origin.y);

                        // Vertical log-frequency grid lines
                        for &hz in &EQ_GRID_HZ {
                            let x = ox + eq_freq_to_norm_x(hz) * w;
                            window.paint_quad(fill(
                                bounds(point(px(x), px(oy)), size(px(1.0), px(h))),
                                p_paint.bg_subtle,
                            ));
                        }
                        // Horizontal dB grid lines (0 dB stronger)
                        for &db in &EQ_GRID_DB {
                            let y = oy + eq_db_to_norm_y(db) * h;
                            let color = if db == 0.0 {
                                p_paint.border_subtle
                            } else {
                                p_paint.bg_subtle
                            };
                            window.paint_quad(fill(
                                bounds(point(px(ox), px(y)), size(px(w), px(1.0))),
                                color,
                            ));
                        }

                        // Sample combined response curve from real DSP math
                        let mut pts: Vec<Point<Pixels>> = Vec::with_capacity(EQ_CURVE_POINTS);
                        for i in 0..EQ_CURVE_POINTS {
                            let t = i as f32 / (EQ_CURVE_POINTS - 1) as f32;
                            let hz = ratio_to_hz(t, MIN_EQ_FREQ_HZ, MAX_EQ_FREQ_HZ);
                            let db = evaluate_eq_response_db(&eq_for_paint, sr, hz);
                            let x = ox + t * w;
                            let y = oy + eq_db_to_norm_y(db) * h;
                            pts.push(point(px(x), px(y)));
                        }

                        let curve_color = if eq_for_paint.enabled {
                            p_paint.accent
                        } else {
                            p_paint.text_muted
                        };
                        let zero_y = oy + eq_db_to_norm_y(0.0) * h;

                        // Soft filled area under/over 0 dB line
                        if let Some(&first) = pts.first() {
                            let mut fill_path = PathBuilder::fill();
                            fill_path.move_to(point(first.x, px(zero_y)));
                            for &pt in &pts {
                                fill_path.line_to(pt);
                            }
                            if let Some(&last) = pts.last() {
                                fill_path.line_to(point(last.x, px(zero_y)));
                            }
                            fill_path.close();
                            if let Ok(path) = fill_path.build() {
                                window.paint_path(path, alpha(curve_color, 0.16));
                            }

                            // Crisp 2px stroke curve
                            let mut stroke_path = PathBuilder::stroke(px(2.0));
                            stroke_path.move_to(first);
                            for &pt in &pts[1..] {
                                stroke_path.line_to(pt);
                            }
                            if let Ok(path) = stroke_path.build() {
                                window.paint_path(path, curve_color);
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            // Subtle axis captions
            .child(
                div()
                    .absolute()
                    .left(px(8.0))
                    .top(px(6.0))
                    .text_size(px(10.0))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child("+18 dB"),
            )
            .child(
                div()
                    .absolute()
                    .left(px(6.0))
                    .bottom(px(6.0))
                    .px(px(2.0))
                    .rounded(px(3.0))
                    .bg(alpha(p.bg_inset, 0.85))
                    .text_size(px(10.0))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child("-18 dB"),
            )
            // 8 band nodes positioned over the canvas
            .children((0..EQ_BAND_COUNT).map(|idx| {
                let b = eq.bands[idx];
                let nx = eq_freq_to_norm_x(b.freq_hz);
                let ny = eq_db_to_norm_y(b.gain_db);
                let is_sel = idx == sel_band;
                let node_bg = if !eq.enabled || !b.enabled {
                    p.text_muted
                } else if is_sel {
                    p.accent
                } else {
                    p.success
                };
                div()
                    .absolute()
                    .left(relative(nx))
                    .top(relative(ny))
                    .size(px(0.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .size(px(if is_sel { 20.0 } else { 16.0 }))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(RADIUS_PILL))
                            .bg(node_bg)
                            .border_2()
                            .border_color(if is_sel { p.white } else { p.bg_surface })
                            .text_size(px(9.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.white)
                            .shadow_sm()
                            .child(format!("{}", idx + 1)),
                    )
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let b = b_down.get();
                    let w = f32::from(b.size.width).max(1.0);
                    let h = f32::from(b.size.height).max(1.0);
                    let rx = f32::from(ev.position.x - b.origin.x);
                    let ry = f32::from(ev.position.y - b.origin.y);
                    let current_eq = view.channel(id).map(|c| c.dsp_chain.eq).unwrap_or_default();
                    let idx = nearest_eq_band(
                        &current_eq,
                        (rx / w).clamp(0.0, 1.0),
                        (ry / h).clamp(0.0, 1.0),
                    );
                    view.selected_eq_band = idx;
                    if ev.click_count >= 2 {
                        view.mutate_channel_dsp(
                            id,
                            |d| {
                                d.eq.enabled = true;
                                d.eq.bands[idx].gain_db = 0.0;
                            },
                            cx,
                        );
                    } else {
                        let (freq, gain) = eq_point_to_freq_gain(rx, ry, w, h);
                        view.mutate_channel_dsp(
                            id,
                            |d| {
                                d.eq.enabled = true;
                                d.eq.bands[idx].enabled = true;
                                d.eq.bands[idx].freq_hz = freq;
                                d.eq.bands[idx].gain_db = gain;
                            },
                            cx,
                        );
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |view, ev: &MouseMoveEvent, _, cx| {
                if ev.dragging() {
                    let b = b_move.get();
                    let w = f32::from(b.size.width).max(1.0);
                    let h = f32::from(b.size.height).max(1.0);
                    let rx = f32::from(ev.position.x - b.origin.x);
                    let ry = f32::from(ev.position.y - b.origin.y);
                    let (freq, gain) = eq_point_to_freq_gain(rx, ry, w, h);
                    let idx = view.selected_eq_band.min(EQ_BAND_COUNT - 1);
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.eq.enabled = true;
                            d.eq.bands[idx].enabled = true;
                            d.eq.bands[idx].freq_hz = freq;
                            d.eq.bands[idx].gain_db = gain;
                        },
                        cx,
                    );
                }
            }));

        // 8 clickable band chips
        let mut band_strip = div().flex().flex_row().gap(px(6.0));
        for idx in 0..EQ_BAND_COUNT {
            let b = eq.bands[idx];
            let selected = idx == sel_band;
            band_strip = band_strip.child(
                div()
                    .id(ElementId::Name(format!("eq-band-tab-{idx}").into()))
                    .flex_1()
                    .min_w(px(0.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(if selected {
                        alpha(p.accent, 0.16)
                    } else {
                        p.bg_inset
                    })
                    .border_1()
                    .border_color(if selected { p.accent } else { p.bg_subtle })
                    .cursor_pointer()
                    .hover(|s| {
                        s.bg(if selected {
                            alpha(p.accent, 0.2)
                        } else {
                            p.bg_hover
                        })
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.selected_eq_band = idx;
                        cx.notify();
                    }))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if b.enabled {
                                        p.text_primary
                                    } else {
                                        p.text_muted
                                    })
                                    .child(format!("B{}", idx + 1)),
                            )
                            .child(div().size(px(5.0)).rounded(px(RADIUS_PILL)).bg(
                                if b.enabled && eq.enabled {
                                    if selected {
                                        p.accent
                                    } else {
                                        p.success
                                    }
                                } else {
                                    p.text_muted
                                },
                            )),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(10.5))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .text_color(p.text_secondary)
                            .child(format_hz(b.freq_hz)),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if b.gain_db.abs() < 0.05 {
                                p.text_muted
                            } else if b.gain_db > 0.0 {
                                p.success
                            } else {
                                p.warn
                            })
                            .child(format_db(b.gain_db)),
                    ),
            );
        }

        // Selected band parameter panel + HPF strip
        let default_hz = EQ_DEFAULT_HZ[sel_band];
        let mut kind_pills = div().flex().items_center().gap(px(4.0));
        for (kind, lbl) in [
            (EqBandKind::LowShelf, "Low Shelf"),
            (EqBandKind::Peak, "Peak"),
            (EqBandKind::HighShelf, "High Shelf"),
        ] {
            kind_pills = kind_pills.child(
                toggle_pill(
                    ElementId::Name(format!("eq-kind-{kind:?}").into()),
                    lbl,
                    band.kind == kind,
                    p.accent,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.mutate_channel_dsp(id, |d| d.eq.bands[sel_band].kind = kind, cx);
                })),
            );
        }

        let band_editor = div()
            .p(px(12.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("Band {} Controls", sel_band + 1)),
                            )
                            .child(kind_pills),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child(if band.enabled { "Active" } else { "Bypassed" }),
                            )
                            .child(switch(
                                ElementId::Name(format!("eq-band-en-{sel_band}").into()),
                                band.enabled,
                                p.accent,
                                p,
                                cx,
                                move |view, cx| {
                                    view.mutate_channel_dsp(
                                        id,
                                        |d| {
                                            d.eq.bands[sel_band].enabled =
                                                !d.eq.bands[sel_band].enabled
                                        },
                                        cx,
                                    );
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(14.0))
                    .child(div().flex_1().min_w(px(0.0)).child(param_slider_row(
                        ElementId::Name(format!("eq-sel-gain-{sel_band}").into()),
                        "Gain",
                        format_db(band.gain_db),
                        range_to_ratio(band.gain_db, MIN_EQ_GAIN_DB, MAX_EQ_GAIN_DB),
                        p.success,
                        p,
                        cx,
                        move |view, input, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.eq.enabled = true;
                                    d.eq.bands[sel_band].gain_db = next_linear(
                                        input,
                                        d.eq.bands[sel_band].gain_db,
                                        MIN_EQ_GAIN_DB,
                                        MAX_EQ_GAIN_DB,
                                        0.5,
                                        0.0,
                                    );
                                },
                                cx,
                            );
                        },
                    )))
                    .child(div().flex_1().min_w(px(0.0)).child(param_slider_row(
                        ElementId::Name(format!("eq-sel-freq-{sel_band}").into()),
                        "Freq",
                        format_hz(band.freq_hz),
                        hz_to_ratio(band.freq_hz, MIN_EQ_FREQ_HZ, MAX_EQ_FREQ_HZ),
                        p.accent,
                        p,
                        cx,
                        move |view, input, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.eq.enabled = true;
                                    d.eq.bands[sel_band].freq_hz = next_hz(
                                        input,
                                        d.eq.bands[sel_band].freq_hz,
                                        MIN_EQ_FREQ_HZ,
                                        MAX_EQ_FREQ_HZ,
                                        default_hz,
                                    );
                                },
                                cx,
                            );
                        },
                    )))
                    .child(div().flex_1().min_w(px(0.0)).child(param_slider_row(
                        ElementId::Name(format!("eq-sel-q-{sel_band}").into()),
                        "Q",
                        format!("{:.2}", band.q),
                        range_to_ratio(band.q, MIN_EQ_Q, MAX_EQ_Q),
                        p.warn,
                        p,
                        cx,
                        move |view, input, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.eq.bands[sel_band].q = next_linear(
                                        input,
                                        d.eq.bands[sel_band].q,
                                        MIN_EQ_Q,
                                        MAX_EQ_Q,
                                        0.1,
                                        1.0,
                                    );
                                },
                                cx,
                            );
                        },
                    ))),
            );

        let hpf = eq.high_pass;
        let hpf_row = div()
            .flex()
            .items_center()
            .gap(px(12.0))
            .pt(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(switch(
                        "eq-hpf-sw",
                        hpf.enabled,
                        p.accent,
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.eq.high_pass.enabled = !d.eq.high_pass.enabled;
                                    if d.eq.high_pass.enabled {
                                        d.eq.enabled = true;
                                    }
                                },
                                cx,
                            );
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::MEDIUM)
                            .child("High-Pass Rumble Filter"),
                    ),
            )
            .child(div().flex_1().child(param_slider_row(
                "eq-hpf-hz",
                "Cutoff",
                format_hz(hpf.freq_hz),
                hz_to_ratio(hpf.freq_hz, HPF_MIN_HZ, HPF_MAX_HZ),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.eq.high_pass.freq_hz = next_hz(
                                input,
                                d.eq.high_pass.freq_hz,
                                HPF_MIN_HZ,
                                HPF_MAX_HZ,
                                80.0,
                            );
                        },
                        cx,
                    );
                },
            )));

        fx_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_SECTION))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("8-Band Visual Equalizer"),
                            )
                            .child(switch(
                                "eq-master-sw",
                                eq.enabled,
                                p.accent,
                                p,
                                cx,
                                move |view, cx| {
                                    view.mutate_channel_dsp(
                                        id,
                                        |d| d.eq.enabled = !d.eq.enabled,
                                        cx,
                                    );
                                },
                            )),
                    )
                    .child(preset_row),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(graph)
                    // Frequency axis in its own footer row, clear of the plot and dB captions.
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .px(px(8.0))
                            .text_size(px(10.0))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .text_color(p.text_muted)
                            .child("50 Hz")
                            .child("250 Hz")
                            .child("1 kHz")
                            .child("4 kHz")
                            .child("16 kHz"),
                    ),
            )
            .child(band_strip)
            .child(band_editor)
            .child(hpf_row)
    }

    fn render_voice_and_dynamics(
        &self,
        ch: &ChannelState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let dsp = ch.dsp_chain;
        let af = dsp.anti_feedback;
        let ns = dsp.noise_suppression;
        let de = dsp.de_esser;
        let gate = dsp.noise_gate;
        let comp = dsp.compressor;
        let lim = dsp.limiter;
        let agc = dsp.auto_gain;
        let ve = dsp.voice_enhancer;
        let ae = dsp.audio_enhancer;
        let sd = dsp.sidechain_duck;
        let is_mic = is_hardware_input_channel(ch);

        // 1-click Voice Presets bar
        let mut preset_pills = div().flex().flex_wrap().gap(px(8.0));
        for (preset, label) in EFFECTS_VOICE_PRESETS {
            let active = !dsp.dsp_bypass && ch.simple_fx.preset == preset && dsp.eq.enabled;
            preset_pills = preset_pills.child(
                toggle_pill(
                    ElementId::Name(format!("eff-vpre-{preset:?}").into()),
                    label,
                    active,
                    p.accent,
                    p,
                )
                .h(px(28.0))
                .px(px(12.0))
                .text_size(px(TEXT_CONTROL))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.apply_voice_preset(id, preset, cx);
                })),
            );
        }

        let voice_presets_card = fx_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(icon(SPARKLES, 15.0, p.accent))
                            .child(
                                div()
                                    .text_size(px(TEXT_SECTION))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Voice Chain Presets"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("One-click studio vocal chains (EQ + Dynamics + RNNoise)"),
                    ),
            )
            .child(preset_pills);

        // Speaker Anti-Feedback & Karaoke Shield
        let af_pct = (af.strength * 100.0).round() as u8;
        let anti_feedback_card = fx_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_CONTROL))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Speaker Anti-Feedback (Karaoke Shield)"),
                                    )
                                    .when(af.enabled, |d| {
                                        d.child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.5))
                                                .rounded(px(RADIUS_PILL))
                                                .bg(alpha(p.success, 0.16))
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.success)
                                                .child(if af.low_latency_mic {
                                                    "Live · Low-Latency"
                                                } else {
                                                    "Live"
                                                }),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child("Adaptive 8-notch howl killer, subtle phase-break shift & non-mic speaker echo cancel"),
                            ),
                    )
                    .child(switch(
                        "eff-af-sw",
                        af.enabled,
                        p.success,
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.anti_feedback.enabled = !d.anti_feedback.enabled;
                                    if d.anti_feedback.enabled {
                                        d.dsp_bypass = false;
                                    }
                                },
                                cx,
                            );
                        },
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(14.0))
                    .child(div().flex_1().min_w(px(0.0)).child(param_slider_row(
                        "eff-af-str",
                        "Strength",
                        format!("{af_pct}%"),
                        af.strength,
                        p.success,
                        p,
                        cx,
                        move |view, input, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.anti_feedback.strength = next_linear(
                                        input,
                                        d.anti_feedback.strength,
                                        0.0,
                                        1.0,
                                        0.05,
                                        0.75,
                                    );
                                },
                                cx,
                            );
                        },
                    )))
                    .child(div().flex_1().min_w(px(0.0)).child(param_slider_row(
                        "eff-af-shift",
                        "Phase Shift",
                        format!("+{:.1} Hz", af.freq_shift_hz),
                        range_to_ratio(
                            af.freq_shift_hz,
                            MIN_ANTI_FEEDBACK_SHIFT_HZ,
                            MAX_ANTI_FEEDBACK_SHIFT_HZ,
                        ),
                        p.accent,
                        p,
                        cx,
                        move |view, input, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.anti_feedback.freq_shift_hz = next_linear(
                                        input,
                                        d.anti_feedback.freq_shift_hz,
                                        MIN_ANTI_FEEDBACK_SHIFT_HZ,
                                        MAX_ANTI_FEEDBACK_SHIFT_HZ,
                                        0.5,
                                        DEFAULT_ANTI_FEEDBACK_SHIFT_HZ,
                                    );
                                },
                                cx,
                            );
                        },
                    ))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.0))
                    .child(
                        toggle_pill(
                            "eff-af-aec",
                            "Speaker Echo Cancel",
                            af.echo_cancel,
                            p.accent,
                            p,
                        )
                        .h(px(26.0))
                        .px(px(10.0))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.anti_feedback.echo_cancel = !d.anti_feedback.echo_cancel,
                                cx,
                            );
                        })),
                    )
                    .child(
                        toggle_pill(
                            "eff-af-lowlat",
                            "Low-Latency Mic Path",
                            af.low_latency_mic,
                            p.success,
                            p,
                        )
                        .h(px(26.0))
                        .px(px(10.0))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| {
                                    d.anti_feedback.low_latency_mic =
                                        !d.anti_feedback.low_latency_mic
                                },
                                cx,
                            );
                        })),
                    )
                    .when(af.enabled && ns.enabled, |d| {
                        d.child(
                            div()
                                .text_size(px(TEXT_CAPTION))
                                .text_color(p.warn)
                                .child("Tip: Turn off RNNoise while singing karaoke for natural vocals and lowest lag"),
                        )
                    }),
            );

        // RNNoise Neural Noise Suppression
        let ns_pct = (ns.strength * 100.0).round() as u8;
        let rnnoise_card = fx_card(p)
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("RNNoise Neural Suppression"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child("Real-time AI removal of fans, AC, and keyboard noise"),
                            ),
                    )
                    .child(switch(
                        "eff-rnnoise-sw",
                        ns.enabled,
                        p.success,
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.noise_suppression.enabled = !d.noise_suppression.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-rnnoise-str",
                "Strength",
                format!("{ns_pct}%"),
                ns.strength,
                p.success,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.noise_suppression.strength = next_linear(
                                input,
                                d.noise_suppression.strength,
                                0.0,
                                1.0,
                                0.05,
                                0.85,
                            );
                        },
                        cx,
                    );
                },
            ));

        // De-Esser
        let de_esser_card = fx_card(p)
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("De-Esser (4:1 Split-Band)"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child(
                                        "Tames harsh S / T sibilance without dulling voice body",
                                    ),
                            ),
                    )
                    .child(switch(
                        "eff-deesser-sw",
                        de.enabled,
                        p.warn,
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.de_esser.enabled = !d.de_esser.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-deesser-hz",
                "Freq",
                format_hz(de.freq_hz),
                hz_to_ratio(de.freq_hz, DEESSER_MIN_HZ, DEESSER_MAX_HZ),
                p.warn,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.de_esser.freq_hz = next_hz(
                                input,
                                d.de_esser.freq_hz,
                                DEESSER_MIN_HZ,
                                DEESSER_MAX_HZ,
                                6_500.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-deesser-th",
                "Threshold",
                format_db(de.threshold_db),
                range_to_ratio(de.threshold_db, DEESSER_MIN_TH_DB, DEESSER_MAX_TH_DB),
                p.warn,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.de_esser.threshold_db = next_linear(
                                input,
                                d.de_esser.threshold_db,
                                DEESSER_MIN_TH_DB,
                                DEESSER_MAX_TH_DB,
                                1.0,
                                -24.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-deesser-rng",
                "Max Cut",
                format_db(-de.range_db),
                range_to_ratio(de.range_db, DEESSER_MIN_RANGE_DB, DEESSER_MAX_RANGE_DB),
                p.warn,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.de_esser.range_db = next_linear(
                                input,
                                d.de_esser.range_db,
                                DEESSER_MIN_RANGE_DB,
                                DEESSER_MAX_RANGE_DB,
                                0.5,
                                6.0,
                            );
                        },
                        cx,
                    );
                },
            ));

        // Noise Gate
        let gate_card = fx_card(p)
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Noise Gate"),
                            )
                            .child(self.meter_cache.live_gate_badge(id, cx)),
                    )
                    .child(switch(
                        "eff-gate-sw",
                        gate.enabled,
                        p.success,
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.noise_gate.enabled = !d.noise_gate.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-gate-th",
                "Threshold",
                format_db(gate.threshold_db),
                range_to_ratio(
                    gate.threshold_db,
                    MIN_GATE_THRESHOLD_DB,
                    MAX_GATE_THRESHOLD_DB,
                ),
                p.success,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.noise_gate.threshold_db = next_linear(
                                input,
                                d.noise_gate.threshold_db,
                                MIN_GATE_THRESHOLD_DB,
                                MAX_GATE_THRESHOLD_DB,
                                1.0,
                                -45.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-gate-rel",
                "Release",
                format!("{:.0} ms", gate.release_ms),
                range_to_ratio(gate.release_ms, MIN_GATE_RELEASE_MS, MAX_GATE_RELEASE_MS),
                p.success,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.noise_gate.release_ms = next_linear(
                                input,
                                d.noise_gate.release_ms,
                                MIN_GATE_RELEASE_MS,
                                MAX_GATE_RELEASE_MS,
                                10.0,
                                120.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-gate-hys",
                "Hysteresis",
                format!("{:.1} dB", gate.hysteresis_db),
                range_to_ratio(
                    gate.hysteresis_db,
                    MIN_GATE_HYSTERESIS_DB,
                    MAX_GATE_HYSTERESIS_DB,
                ),
                p.success,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.noise_gate.hysteresis_db = next_linear(
                                input,
                                d.noise_gate.hysteresis_db,
                                MIN_GATE_HYSTERESIS_DB,
                                MAX_GATE_HYSTERESIS_DB,
                                0.5,
                                4.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-gate-rng",
                "Range",
                format_db(gate.range_db),
                range_to_ratio(gate.range_db, MIN_GATE_RANGE_DB, MAX_GATE_RANGE_DB),
                p.success,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.noise_gate.range_db = next_linear(
                                input,
                                d.noise_gate.range_db,
                                MIN_GATE_RANGE_DB,
                                MAX_GATE_RANGE_DB,
                                2.0,
                                -60.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(px(2.0))
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("120 Hz Sidechain HPF"),
                    )
                    .child(switch(
                        "eff-gate-hpf",
                        gate.sidechain_hpf,
                        p.success,
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.noise_gate.sidechain_hpf = !d.noise_gate.sidechain_hpf,
                                cx,
                            );
                        },
                    )),
            );

        // Compressor + live GR bar
        let comp_card = fx_card(p)
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Compressor"),
                    )
                    .child(switch(
                        "eff-comp-sw",
                        comp.enabled,
                        p.accent,
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.compressor.enabled = !d.compressor.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-comp-th",
                "Threshold",
                format_db(comp.threshold_db),
                range_to_ratio(
                    comp.threshold_db,
                    MIN_COMP_THRESHOLD_DB,
                    MAX_COMP_THRESHOLD_DB,
                ),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.compressor.threshold_db = next_linear(
                                input,
                                d.compressor.threshold_db,
                                MIN_COMP_THRESHOLD_DB,
                                MAX_COMP_THRESHOLD_DB,
                                1.0,
                                -18.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-comp-rat",
                "Ratio",
                format_ratio(comp.ratio),
                range_to_ratio(comp.ratio, MIN_COMP_RATIO, MAX_COMP_RATIO),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.compressor.ratio = next_linear(
                                input,
                                d.compressor.ratio,
                                MIN_COMP_RATIO,
                                MAX_COMP_RATIO,
                                0.5,
                                3.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-comp-mk",
                "Makeup",
                format_db(comp.makeup_gain_db),
                range_to_ratio(comp.makeup_gain_db, MIN_COMP_MAKEUP_DB, MAX_COMP_MAKEUP_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.compressor.makeup_gain_db = next_linear(
                                input,
                                d.compressor.makeup_gain_db,
                                MIN_COMP_MAKEUP_DB,
                                MAX_COMP_MAKEUP_DB,
                                0.5,
                                0.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-comp-knee",
                "Soft Knee",
                format!("{:.1} dB", comp.knee_db),
                range_to_ratio(comp.knee_db, MIN_COMP_KNEE_DB, MAX_COMP_KNEE_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.compressor.knee_db = next_linear(
                                input,
                                d.compressor.knee_db,
                                MIN_COMP_KNEE_DB,
                                MAX_COMP_KNEE_DB,
                                1.0,
                                6.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(64.0))
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("Reduction"),
                    )
                    .child(div().flex_1().child(self.meter_cache.live_gr_bar(id, cx))),
            );

        // Brickwall Limiter
        let lim_card = fx_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Brickwall Limiter"),
                    )
                    .child(switch(
                        "eff-lim-sw",
                        lim.enabled,
                        p.warn,
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.limiter.enabled = !d.limiter.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-lim-ceil",
                "Ceiling",
                format_db(lim.ceiling_db),
                range_to_ratio(
                    lim.ceiling_db,
                    MIN_LIMITER_CEILING_DB,
                    MAX_LIMITER_CEILING_DB,
                ),
                p.warn,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.limiter.ceiling_db = next_linear(
                                input,
                                d.limiter.ceiling_db,
                                MIN_LIMITER_CEILING_DB,
                                MAX_LIMITER_CEILING_DB,
                                0.5,
                                -1.0,
                            );
                        },
                        cx,
                    );
                },
            ));

        // Auto-Gain (Speech Leveller)
        let agc_card = fx_card(p)
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Auto-Gain (AGC)"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child(
                                    "Keeps quiet/loud speech steady without boosting room noise",
                                ),
                            ),
                    )
                    .child(switch(
                        "eff-agc-sw",
                        agc.enabled,
                        p.accent,
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.auto_gain.enabled = !d.auto_gain.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-agc-target",
                "Target",
                format!("{:.1} LUFS", agc.target_lufs),
                range_to_ratio(agc.target_lufs, MIN_AGC_TARGET_LUFS, MAX_AGC_TARGET_LUFS),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.auto_gain.target_lufs = next_linear(
                                input,
                                d.auto_gain.target_lufs,
                                MIN_AGC_TARGET_LUFS,
                                MAX_AGC_TARGET_LUFS,
                                0.5,
                                -18.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-agc-boost",
                "Max Boost",
                format!("+{:.1} dB", agc.max_boost_db),
                range_to_ratio(agc.max_boost_db, 0.0, MAX_AGC_BOOST_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.auto_gain.max_boost_db = next_linear(
                                input,
                                d.auto_gain.max_boost_db,
                                0.0,
                                MAX_AGC_BOOST_DB,
                                1.0,
                                15.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-agc-cut",
                "Max Cut",
                format!("-{:.1} dB", agc.max_cut_db),
                range_to_ratio(agc.max_cut_db, 0.0, MAX_AGC_CUT_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.auto_gain.max_cut_db = next_linear(
                                input,
                                d.auto_gain.max_cut_db,
                                0.0,
                                MAX_AGC_CUT_DB,
                                1.0,
                                12.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-agc-floor",
                "Floor",
                format_db(agc.noise_floor_db),
                range_to_ratio(agc.noise_floor_db, MIN_AGC_FLOOR_DB, MAX_AGC_FLOOR_DB),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.auto_gain.noise_floor_db = next_linear(
                                input,
                                d.auto_gain.noise_floor_db,
                                MIN_AGC_FLOOR_DB,
                                MAX_AGC_FLOOR_DB,
                                1.0,
                                -52.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-agc-spd",
                "Speed",
                format!("{}%", (agc.speed * 100.0).round() as u8),
                agc.speed,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.auto_gain.speed =
                                next_linear(input, d.auto_gain.speed, 0.0, 1.0, 0.05, 0.45);
                        },
                        cx,
                    );
                },
            ));

        // Voice Enhancer (Plosive Guard, Breath Control, Warmth, Presence)
        let voice_enhancer_card = fx_card(p)
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Voice Enhancer"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child(
                                        "Plosive pop shield, breath softening, chest warmth & air",
                                    ),
                            ),
                    )
                    .child(switch(
                        "eff-ve-sw",
                        ve.enabled,
                        p.success,
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.voice_enhancer.enabled = !d.voice_enhancer.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "eff-ve-plosive",
                "Pop Guard",
                format!("{}%", (ve.plosive_reduction * 100.0).round() as u8),
                ve.plosive_reduction,
                p.success,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.voice_enhancer.plosive_reduction = next_linear(
                                input,
                                d.voice_enhancer.plosive_reduction,
                                0.0,
                                1.0,
                                0.05,
                                0.45,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ve-breath",
                "Breath Cut",
                format!("{}%", (ve.breath_control * 100.0).round() as u8),
                ve.breath_control,
                p.success,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.voice_enhancer.breath_control = next_linear(
                                input,
                                d.voice_enhancer.breath_control,
                                0.0,
                                1.0,
                                0.05,
                                0.35,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ve-warm",
                "Warmth",
                format!("{}%", (ve.warmth * 100.0).round() as u8),
                ve.warmth,
                p.success,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.voice_enhancer.warmth =
                                next_linear(input, d.voice_enhancer.warmth, 0.0, 1.0, 0.05, 0.30);
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ve-pres",
                "Presence",
                format!("{}%", (ve.presence * 100.0).round() as u8),
                ve.presence,
                p.success,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.voice_enhancer.presence =
                                next_linear(input, d.voice_enhancer.presence, 0.0, 1.0, 0.05, 0.35);
                        },
                        cx,
                    );
                },
            ));

        // Audio Enhancer (Music Clarity, Warm Bass, Cinema Wide, Night Mode, FPS Footsteps)
        let mut ae_presets = div().flex().flex_wrap().gap(px(6.0));
        for preset in AudioEnhancerPreset::ALL {
            let active = ae.enabled && ae.preset == preset && preset != AudioEnhancerPreset::Off;
            ae_presets = ae_presets.child(
                toggle_pill(
                    ElementId::Name(format!("eff-ae-pre-{preset:?}").into()),
                    preset.label(),
                    active,
                    p.accent,
                    p,
                )
                .h(px(24.0))
                .px(px(9.0))
                .text_size(px(TEXT_CAPTION))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.mutate_channel_dsp(id, |d| d.audio_enhancer = preset.to_config(), cx);
                })),
            );
        }
        let audio_enhancer_card = fx_card(p)
            .flex_1()
            .min_w(px(0.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Audio Enhancer"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child("Bass-mono stereo widener, clarity exciter, night mode & footsteps"),
                            ),
                    )
                    .child(switch(
                        "eff-ae-sw",
                        ae.enabled,
                        p.accent,
                        p,
                        cx,
                        move |view, cx| {
                            view.mutate_channel_dsp(
                                id,
                                |d| d.audio_enhancer.enabled = !d.audio_enhancer.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(ae_presets)
            .child(param_slider_row(
                "eff-ae-bass",
                "Bass Punch",
                format!("{}%", (ae.bass_boost * 100.0).round() as u8),
                ae.bass_boost,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.audio_enhancer.bass_boost = next_linear(
                                input,
                                d.audio_enhancer.bass_boost,
                                0.0,
                                1.0,
                                0.05,
                                0.35,
                            );
                            d.audio_enhancer.preset = AudioEnhancerPreset::Custom;
                            d.audio_enhancer.enabled = true;
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ae-clr",
                "Clarity",
                format!("{}%", (ae.clarity * 100.0).round() as u8),
                ae.clarity,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.audio_enhancer.clarity = next_linear(
                                input,
                                d.audio_enhancer.clarity,
                                0.0,
                                1.0,
                                0.05,
                                0.30,
                            );
                            d.audio_enhancer.preset = AudioEnhancerPreset::Custom;
                            d.audio_enhancer.enabled = true;
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ae-wide",
                "Width",
                format!("{}%", (ae.stereo_width * 100.0).round() as u16),
                range_to_ratio(ae.stereo_width, 0.0, 2.0),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.audio_enhancer.stereo_width = next_linear(
                                input,
                                d.audio_enhancer.stereo_width,
                                0.0,
                                2.0,
                                0.05,
                                1.0,
                            );
                            d.audio_enhancer.preset = AudioEnhancerPreset::Custom;
                            d.audio_enhancer.enabled = true;
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ae-loud",
                "Night Mode",
                format!("{}%", (ae.loudness_mode * 100.0).round() as u8),
                ae.loudness_mode,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.audio_enhancer.loudness_mode = next_linear(
                                input,
                                d.audio_enhancer.loudness_mode,
                                0.0,
                                1.0,
                                0.05,
                                0.0,
                            );
                            d.audio_enhancer.preset = AudioEnhancerPreset::Custom;
                            d.audio_enhancer.enabled = true;
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "eff-ae-foot",
                "Footsteps",
                format!("{}%", (ae.footsteps_boost * 100.0).round() as u8),
                ae.footsteps_boost,
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    view.mutate_channel_dsp(
                        id,
                        |d| {
                            d.audio_enhancer.footsteps_boost = next_linear(
                                input,
                                d.audio_enhancer.footsteps_boost,
                                0.0,
                                1.0,
                                0.05,
                                0.0,
                            );
                            d.audio_enhancer.preset = AudioEnhancerPreset::Custom;
                            d.audio_enhancer.enabled = true;
                        },
                        cx,
                    );
                },
            ));

        // 0.0 ms Mic Sidechain Auto-Ducking (non-mic playback channels)
        let duck_card = (!is_mic).then(|| {
            fx_card(p)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(TEXT_CONTROL))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Mic Auto-Ducking"),
                                )
                                .child(
                                    div()
                                        .text_size(px(TEXT_CAPTION))
                                        .text_color(p.text_muted)
                                        .child("Smoothly lowers this channel while you speak into your mic"),
                                ),
                        )
                        .child(switch(
                            "eff-duck-sw",
                            sd.enabled,
                            p.warn,
                            p,
                            cx,
                            move |view, cx| {
                                view.mutate_channel_dsp(
                                    id,
                                    |d| d.sidechain_duck.enabled = !d.sidechain_duck.enabled,
                                    cx,
                                );
                            },
                        )),
                )
                .child(param_slider_row(
                    "eff-duck-dep",
                    "Duck Depth",
                    format!("-{:.1} dB", sd.depth_db),
                    range_to_ratio(sd.depth_db, MIN_DUCK_DEPTH_DB, MAX_DUCK_DEPTH_DB),
                    p.warn,
                    p,
                    cx,
                    move |view, input, cx| {
                        view.mutate_channel_dsp(
                            id,
                            |d| {
                                d.sidechain_duck.depth_db = next_linear(
                                    input,
                                    d.sidechain_duck.depth_db,
                                    MIN_DUCK_DEPTH_DB,
                                    MAX_DUCK_DEPTH_DB,
                                    1.0,
                                    8.0,
                                );
                            },
                            cx,
                        );
                    },
                ))
                .child(param_slider_row(
                    "eff-duck-th",
                    "Mic Trigger",
                    format_db(sd.threshold_db),
                    range_to_ratio(
                        sd.threshold_db,
                        MIN_DUCK_THRESHOLD_DB,
                        MAX_DUCK_THRESHOLD_DB,
                    ),
                    p.warn,
                    p,
                    cx,
                    move |view, input, cx| {
                        view.mutate_channel_dsp(
                            id,
                            |d| {
                                d.sidechain_duck.threshold_db = next_linear(
                                    input,
                                    d.sidechain_duck.threshold_db,
                                    MIN_DUCK_THRESHOLD_DB,
                                    MAX_DUCK_THRESHOLD_DB,
                                    1.0,
                                    -32.0,
                                );
                            },
                            cx,
                        );
                    },
                ))
                .child(param_slider_row(
                    "eff-duck-atk",
                    "Attack",
                    format!("{:.0} ms", sd.attack_ms),
                    range_to_ratio(sd.attack_ms, MIN_DUCK_ATTACK_MS, MAX_DUCK_ATTACK_MS),
                    p.warn,
                    p,
                    cx,
                    move |view, input, cx| {
                        view.mutate_channel_dsp(
                            id,
                            |d| {
                                d.sidechain_duck.attack_ms = next_linear(
                                    input,
                                    d.sidechain_duck.attack_ms,
                                    MIN_DUCK_ATTACK_MS,
                                    MAX_DUCK_ATTACK_MS,
                                    2.0,
                                    15.0,
                                );
                            },
                            cx,
                        );
                    },
                ))
                .child(param_slider_row(
                    "eff-duck-rel",
                    "Release",
                    format!("{:.0} ms", sd.release_ms),
                    range_to_ratio(sd.release_ms, MIN_DUCK_RELEASE_MS, MAX_DUCK_RELEASE_MS),
                    p.warn,
                    p,
                    cx,
                    move |view, input, cx| {
                        view.mutate_channel_dsp(
                            id,
                            |d| {
                                d.sidechain_duck.release_ms = next_linear(
                                    input,
                                    d.sidechain_duck.release_ms,
                                    MIN_DUCK_RELEASE_MS,
                                    MAX_DUCK_RELEASE_MS,
                                    25.0,
                                    320.0,
                                );
                            },
                            cx,
                        );
                    },
                ))
        });

        let enhancers_row = div()
            .flex()
            .flex_row()
            .gap(px(12.0))
            .child(agc_card)
            .child(voice_enhancer_card);

        let playback_row = if let Some(duck) = duck_card {
            div()
                .flex()
                .flex_row()
                .gap(px(12.0))
                .child(audio_enhancer_card)
                .child(duck)
        } else {
            div().flex().flex_col().child(audio_enhancer_card)
        };

        let top_cards = if is_mic {
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(voice_presets_card)
                .child(enhancers_row)
                .child(anti_feedback_card)
                .child(playback_row)
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(playback_row)
                .child(voice_presets_card)
                .child(enhancers_row)
                .child(anti_feedback_card)
        };

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(top_cards)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(12.0))
                    .child(rnnoise_card)
                    .child(de_esser_card),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(12.0))
                                    .child(gate_card)
                                    .child(comp_card),
                            )
                            .child(lim_card),
                    )
                    .child(self.render_intellipan_card(ch, p, cx).bg(p.bg_surface)),
            )
    }

    fn render_spatial_audio_card(
        &self,
        ch: &ChannelState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let sp = ch.dsp_chain.spatial;
        let mode = sp.mode;
        let active_accent = match mode {
            SpatialMode::Orbit8D => p.success,
            SpatialMode::Spatial3D => p.accent,
            SpatialMode::Off => p.text_muted,
        };

        let make_mode = |target: SpatialMode| -> ViewAction {
            Rc::new(move |v, cx| {
                let mut next = v.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                next.mode = target;
                v.set_channel_spatial(id, next, cx);
            })
        };

        let status_label = match mode {
            SpatialMode::Off => "Bypassed".to_owned(),
            SpatialMode::Spatial3D => format!("3D · {}", format_azimuth_deg(sp.azimuth_deg)),
            SpatialMode::Orbit8D => {
                let dir = match sp.orbit_pattern {
                    OrbitPattern::Clockwise => "CW",
                    OrbitPattern::CounterClockwise => "CCW",
                    OrbitPattern::PingPong => "Ping-Pong",
                };
                format!("8D Orbit · {:.2} Hz · {dir}", sp.orbit_rate_hz)
            }
        };

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(GLOBE, 16.0, active_accent))
                    .child(
                        div()
                            .text_size(px(TEXT_BODY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Spatial Audio & 8D Audio"),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .h(px(20.0))
                            .flex()
                            .items_center()
                            .rounded(px(RADIUS_PILL))
                            .bg(if mode == SpatialMode::Off {
                                p.bg_elevated
                            } else {
                                alpha(active_accent, 0.14)
                            })
                            .border_1()
                            .border_color(if mode == SpatialMode::Off {
                                p.bg_subtle
                            } else {
                                alpha(active_accent, 0.35)
                            })
                            .text_size(px(10.5))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if mode == SpatialMode::Off {
                                p.text_muted
                            } else {
                                active_accent
                            })
                            .child(status_label),
                    ),
            )
            .child(segmented(
                "eff-spatial-mode",
                vec![
                    (
                        "Off".into(),
                        mode == SpatialMode::Off,
                        make_mode(SpatialMode::Off),
                    ),
                    (
                        "Spatial 3D".into(),
                        mode == SpatialMode::Spatial3D,
                        make_mode(SpatialMode::Spatial3D),
                    ),
                    (
                        "8D Orbit".into(),
                        mode == SpatialMode::Orbit8D,
                        make_mode(SpatialMode::Orbit8D),
                    ),
                ],
                p,
                cx,
            ));

        // 7 one-click Spatial & 8D presets
        let mut preset_row = div().flex().flex_wrap().items_center().gap(px(6.0));
        for preset in SpatialPreset::ALL {
            let active = sp == preset.to_spatial_config();
            let accent = if matches!(
                preset,
                SpatialPreset::Orbit8DSlow | SpatialPreset::Orbit8DClub
            ) {
                p.success
            } else {
                p.accent
            };
            preset_row = preset_row.child(
                toggle_pill(
                    ElementId::Name(format!("eff-sp-pre-{preset:?}").into()),
                    spatial_preset_label(preset),
                    active,
                    accent,
                    p,
                )
                .h(px(26.0))
                .px(px(10.0))
                .text_size(px(TEXT_CAPTION))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.apply_channel_spatial_preset(id, preset, cx);
                })),
            );
        }

        // Interactive 360° Soundstage Radar (`gpui::canvas`, zero `.repeat()` animation)
        let radar_bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let (b_down, b_move, b_paint) = (
            radar_bounds.clone(),
            radar_bounds.clone(),
            radar_bounds.clone(),
        );
        let p_paint = *p;
        let sp_paint = sp;
        let (puck_nx, puck_ny) = spatial_azimuth_depth_to_radar_norm(sp.azimuth_deg, sp.depth);

        let radar = div()
            .id("eff-spatial-radar")
            .relative()
            .flex_none()
            .size(px(SPATIAL_RADAR_PX))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_inset)
            .border_1()
            .border_color(if mode == SpatialMode::Off {
                p.border_subtle
            } else {
                alpha(active_accent, 0.42)
            })
            .overflow_hidden()
            .cursor_pointer()
            .child(
                canvas(
                    move |b, _, _| {
                        b_paint.set(b);
                        b
                    },
                    move |b, _, window, _| {
                        let ox = f32::from(b.origin.x);
                        let oy = f32::from(b.origin.y);
                        let w = f32::from(b.size.width).max(1.0);
                        let h = f32::from(b.size.height).max(1.0);
                        let cx = ox + w * 0.5;
                        let cy = oy + h * 0.5;
                        let max_r = w.min(h) * SPATIAL_OUTER_RING_FRAC;

                        // 3 concentric acoustic rings
                        for (idx, frac) in [0.36_f32, 0.68, 1.0].into_iter().enumerate() {
                            let color = if idx == 2 {
                                p_paint.border_subtle
                            } else {
                                p_paint.bg_subtle
                            };
                            paint_radar_circle(cx, cy, max_r * frac, 1.0, color, window);
                        }

                        // Crosshairs inside the outer soundstage circle
                        window.paint_quad(fill(
                            bounds(
                                point(px(cx - max_r), px(cy - 0.5)),
                                size(px(max_r * 2.0), px(1.0)),
                            ),
                            p_paint.bg_subtle,
                        ));
                        window.paint_quad(fill(
                            bounds(
                                point(px(cx - 0.5), px(cy - max_r)),
                                size(px(1.0), px(max_r * 2.0)),
                            ),
                            p_paint.bg_subtle,
                        ));

                        // Centered listener head + headphone earcup silhouette
                        paint_radar_disc(cx, cy, 10.0, alpha(p_paint.bg_elevated, 0.95), window);
                        paint_radar_circle(cx, cy, 10.0, 1.25, p_paint.border_subtle, window);
                        // Nose/front direction pip
                        paint_radar_disc(cx, cy - 11.5, 2.2, p_paint.text_secondary, window);
                        // L/R earcup pads
                        window.paint_quad(fill(
                            bounds(point(px(cx - 13.0), px(cy - 4.5)), size(px(3.0), px(9.0))),
                            p_paint.text_muted,
                        ));
                        window.paint_quad(fill(
                            bounds(point(px(cx + 10.0), px(cy - 4.5)), size(px(3.0), px(9.0))),
                            p_paint.text_muted,
                        ));

                        match sp_paint.mode {
                            SpatialMode::Spatial3D => {
                                let (nx, ny) = spatial_azimuth_depth_to_radar_norm(
                                    sp_paint.azimuth_deg,
                                    sp_paint.depth,
                                );
                                let sx = ox + nx * w;
                                let sy = oy + ny * h;
                                // Acoustic vector ray from listener to sound source
                                let mut ray = PathBuilder::stroke(px(1.5));
                                ray.move_to(point(px(cx), px(cy)));
                                ray.line_to(point(px(sx), px(sy)));
                                if let Ok(path) = ray.build() {
                                    window.paint_path(path, alpha(p_paint.accent, 0.55));
                                }
                                // Soft spatial halo around source puck
                                paint_radar_disc(sx, sy, 14.0, alpha(p_paint.accent, 0.16), window);
                            }
                            SpatialMode::Orbit8D => {
                                let orbit_r = (sp_paint.depth.clamp(0.32, 1.0)) * max_r;
                                match sp_paint.orbit_pattern {
                                    OrbitPattern::Clockwise | OrbitPattern::CounterClockwise => {
                                        paint_radar_circle(
                                            cx,
                                            cy,
                                            orbit_r,
                                            2.0,
                                            alpha(p_paint.success, 0.78),
                                            window,
                                        );
                                        // Static direction arrow at +45° (CW) or -45° (CCW)
                                        let cw = sp_paint.orbit_pattern == OrbitPattern::Clockwise;
                                        let ang = if cw {
                                            std::f32::consts::FRAC_PI_4
                                        } else {
                                            -std::f32::consts::FRAC_PI_4
                                        };
                                        let ax = cx + orbit_r * ang.sin();
                                        let ay = cy - orbit_r * ang.cos();
                                        // Tangent direction along orbit
                                        let (tx, ty) = if cw {
                                            (ang.cos(), ang.sin())
                                        } else {
                                            (-ang.cos(), -ang.sin())
                                        };
                                        let (rx, ry) = (-ty, tx);
                                        let mut arrow = PathBuilder::fill();
                                        arrow.move_to(point(px(ax + tx * 6.5), px(ay + ty * 6.5)));
                                        arrow.line_to(point(
                                            px(ax - tx * 4.5 + rx * 4.5),
                                            px(ay - ty * 4.5 + ry * 4.5),
                                        ));
                                        arrow.line_to(point(
                                            px(ax - tx * 4.5 - rx * 4.5),
                                            px(ay - ty * 4.5 - ry * 4.5),
                                        ));
                                        arrow.close();
                                        if let Ok(path) = arrow.build() {
                                            window.paint_path(path, p_paint.success);
                                        }
                                    }
                                    OrbitPattern::PingPong => {
                                        // Front ±90° semicircular sweep arc
                                        let mut arc = PathBuilder::stroke(px(2.2));
                                        for i in 0..=32 {
                                            let a = -std::f32::consts::FRAC_PI_2
                                                + (i as f32 / 32.0) * std::f32::consts::PI;
                                            let pt = point(
                                                px(cx + orbit_r * a.sin()),
                                                px(cy - orbit_r * a.cos()),
                                            );
                                            if i == 0 {
                                                arc.move_to(pt);
                                            } else {
                                                arc.line_to(pt);
                                            }
                                        }
                                        if let Ok(path) = arc.build() {
                                            window.paint_path(path, alpha(p_paint.success, 0.82));
                                        }
                                        paint_radar_disc(
                                            cx - orbit_r,
                                            cy,
                                            4.0,
                                            p_paint.success,
                                            window,
                                        );
                                        paint_radar_disc(
                                            cx + orbit_r,
                                            cy,
                                            4.0,
                                            p_paint.success,
                                            window,
                                        );
                                    }
                                }
                            }
                            SpatialMode::Off => {}
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            // Directional angle captions
            .child(
                div()
                    .absolute()
                    .top(px(5.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .text_size(px(9.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child("Front 0°"),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(5.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .text_size(px(9.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child("Back 180°"),
            )
            .child(
                div()
                    .absolute()
                    .left(px(5.0))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .text_size(px(9.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child("L -90°"),
            )
            .child(
                div()
                    .absolute()
                    .right(px(5.0))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .text_size(px(9.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child("R +90°"),
            )
            // Draggable source puck (Spatial 3D mode)
            .when(mode == SpatialMode::Spatial3D, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(relative(puck_nx))
                        .top(relative(puck_ny))
                        .size(px(0.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(px(16.0))
                                .flex_none()
                                .rounded(px(RADIUS_PILL))
                                .bg(p.accent)
                                .border_2()
                                .border_color(p.white)
                                .shadow_sm(),
                        ),
                )
            })
            // Static 8D orbit speed badge (no animation loop)
            .when(mode == SpatialMode::Orbit8D, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(22.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(8.0))
                                .h(px(18.0))
                                .flex()
                                .items_center()
                                .rounded(px(RADIUS_PILL))
                                .bg(alpha(p.bg_surface, 0.92))
                                .border_1()
                                .border_color(alpha(p.success, 0.45))
                                .text_size(px(10.0))
                                .font_family(MONO_FONT_FAMILY)
                                .font_features(tabular_nums())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.success)
                                .child(format!("{:.2} Hz", sp.orbit_rate_hz)),
                        ),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    if ev.click_count >= 2 {
                        next.azimuth_deg = 0.0;
                        next.depth = 0.30;
                        view.set_channel_spatial(id, next, cx);
                    } else {
                        let b = b_down.get();
                        let (az, depth) = spatial_radar_point_to_azimuth_depth(
                            f32::from(ev.position.x - b.origin.x),
                            f32::from(ev.position.y - b.origin.y),
                            f32::from(b.size.width),
                            f32::from(b.size.height),
                        );
                        if next.mode == SpatialMode::Off {
                            next.mode = SpatialMode::Spatial3D;
                        }
                        if next.mode == SpatialMode::Spatial3D {
                            next.azimuth_deg = az;
                        }
                        next.depth = depth;
                        view.set_channel_spatial(id, next, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |view, ev: &MouseMoveEvent, _, cx| {
                if ev.dragging() {
                    let b = b_move.get();
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    let (az, depth) = spatial_radar_point_to_azimuth_depth(
                        f32::from(ev.position.x - b.origin.x),
                        f32::from(ev.position.y - b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                    );
                    if next.mode == SpatialMode::Off {
                        next.mode = SpatialMode::Spatial3D;
                    }
                    if next.mode == SpatialMode::Spatial3D {
                        next.azimuth_deg = az;
                    }
                    next.depth = depth;
                    view.set_channel_spatial(id, next, cx);
                }
            }));

        let make_pattern = |pat: OrbitPattern| -> ViewAction {
            Rc::new(move |v, cx| {
                let mut next = v.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                next.orbit_pattern = pat;
                if next.mode == SpatialMode::Off {
                    next.mode = SpatialMode::Orbit8D;
                }
                v.set_channel_spatial(id, next, cx);
            })
        };

        let sliders_col = div()
            .flex_1()
            .min_w(px(260.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(param_slider_row(
                "eff-sp-az",
                "Azimuth",
                format_azimuth_deg(sp.azimuth_deg),
                range_to_ratio(
                    sp.azimuth_deg,
                    MIN_SPATIAL_AZIMUTH_DEG,
                    MAX_SPATIAL_AZIMUTH_DEG,
                ),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    next.azimuth_deg = next_linear(
                        input,
                        next.azimuth_deg,
                        MIN_SPATIAL_AZIMUTH_DEG,
                        MAX_SPATIAL_AZIMUTH_DEG,
                        5.0,
                        0.0,
                    );
                    if next.mode == SpatialMode::Off {
                        next.mode = SpatialMode::Spatial3D;
                    }
                    view.set_channel_spatial(id, next, cx);
                },
            ))
            .child(param_slider_row(
                "eff-sp-width",
                "Width",
                format!("{}%", (sp.width * 100.0).round() as u32),
                range_to_ratio(sp.width, MIN_SPATIAL_WIDTH, MAX_SPATIAL_WIDTH),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    next.width = next_linear(
                        input,
                        next.width,
                        MIN_SPATIAL_WIDTH,
                        MAX_SPATIAL_WIDTH,
                        0.05,
                        1.0,
                    );
                    if next.mode == SpatialMode::Off {
                        next.mode = SpatialMode::Spatial3D;
                    }
                    view.set_channel_spatial(id, next, cx);
                },
            ))
            .child(param_slider_row(
                "eff-sp-depth",
                "Room Depth",
                format!("{}%", (sp.depth * 100.0).round() as u32),
                range_to_ratio(sp.depth, MIN_SPATIAL_DEPTH, MAX_SPATIAL_DEPTH),
                p.accent,
                p,
                cx,
                move |view, input, cx| {
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    next.depth = next_linear(
                        input,
                        next.depth,
                        MIN_SPATIAL_DEPTH,
                        MAX_SPATIAL_DEPTH,
                        0.05,
                        0.30,
                    );
                    if next.mode == SpatialMode::Off {
                        next.mode = SpatialMode::Spatial3D;
                    }
                    view.set_channel_spatial(id, next, cx);
                },
            ))
            .child(param_slider_row(
                "eff-sp-xfeed",
                "Crossfeed",
                format!("{}%", (sp.crossfeed * 100.0).round() as u32),
                range_to_ratio(sp.crossfeed, MIN_SPATIAL_CROSSFEED, MAX_SPATIAL_CROSSFEED),
                p.warn,
                p,
                cx,
                move |view, input, cx| {
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    next.crossfeed = next_linear(
                        input,
                        next.crossfeed,
                        MIN_SPATIAL_CROSSFEED,
                        MAX_SPATIAL_CROSSFEED,
                        0.05,
                        0.0,
                    );
                    if next.mode == SpatialMode::Off {
                        next.mode = SpatialMode::Spatial3D;
                    }
                    view.set_channel_spatial(id, next, cx);
                },
            ))
            .child(param_slider_row(
                "eff-sp-rate",
                "8D Speed",
                format!("{:.2} Hz", sp.orbit_rate_hz),
                range_to_ratio(
                    sp.orbit_rate_hz,
                    MIN_SPATIAL_ORBIT_RATE_HZ,
                    MAX_SPATIAL_ORBIT_RATE_HZ,
                ),
                p.success,
                p,
                cx,
                move |view, input, cx| {
                    let mut next = view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                    next.orbit_rate_hz = next_linear(
                        input,
                        next.orbit_rate_hz,
                        MIN_SPATIAL_ORBIT_RATE_HZ,
                        MAX_SPATIAL_ORBIT_RATE_HZ,
                        0.05,
                        0.20,
                    );
                    if next.mode == SpatialMode::Off {
                        next.mode = SpatialMode::Orbit8D;
                    }
                    view.set_channel_spatial(id, next, cx);
                },
            ))
            .child(
                div()
                    .pt(px(4.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_secondary)
                                    .child("Orbit Pattern"),
                            )
                            .child(segmented_compact(
                                "eff-sp-pat",
                                vec![
                                    (
                                        "Clockwise".into(),
                                        sp.orbit_pattern == OrbitPattern::Clockwise,
                                        make_pattern(OrbitPattern::Clockwise),
                                    ),
                                    (
                                        "Counter-CW".into(),
                                        sp.orbit_pattern == OrbitPattern::CounterClockwise,
                                        make_pattern(OrbitPattern::CounterClockwise),
                                    ),
                                    (
                                        "Ping-Pong".into(),
                                        sp.orbit_pattern == OrbitPattern::PingPong,
                                        make_pattern(OrbitPattern::PingPong),
                                    ),
                                ],
                                p,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_secondary)
                                    .child("Bass Mono (<120 Hz)"),
                            )
                            .child(switch(
                                "eff-sp-bass-mono",
                                sp.bass_mono,
                                p.accent,
                                p,
                                cx,
                                move |view, cx| {
                                    let mut next: SpatialConfig =
                                        view.channel(id).map(|c| c.dsp_chain.spatial).unwrap_or(sp);
                                    next.bass_mono = !next.bass_mono;
                                    view.set_channel_spatial(id, next, cx);
                                },
                            )),
                    ),
            );

        fx_card(p).child(header).child(preset_row).child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(16.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(6.0))
                        .child(radar)
                        .child(div().text_size(px(10.5)).text_color(p.text_muted).child(
                            if mode == SpatialMode::Orbit8D {
                                "Click ring to adjust room depth"
                            } else {
                                "Drag radar to place 3D source · Double-click resets"
                            },
                        )),
                )
                .child(sliders_col),
        )
    }

    fn render_plugin_rack_card(
        &self,
        ch: &ChannelState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let catalog = self.plugin_catalog.as_deref().unwrap_or(&[]);

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(PLUG, 16.0, p.accent))
                    .child(
                        div()
                            .text_size(px(TEXT_BODY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Native VST3 / VST2 / CLAP Plugin Rack"),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .h(px(18.0))
                            .flex()
                            .items_center()
                            .rounded(px(RADIUS_PILL))
                            .bg(p.bg_elevated)
                            .text_size(px(10.5))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .text_color(p.text_secondary)
                            .child(format!("{} installed", catalog.len())),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        button(
                            "eff-add-plug-toggle",
                            Some(PLUS),
                            if self.plugin_picker_open {
                                "Hide Browser"
                            } else {
                                "Add Plugin"
                            },
                            p,
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.plugin_picker_open = !view.plugin_picker_open;
                            if view.plugin_picker_open {
                                view.focus_text_field(TextFieldId::PluginSearch, cx);
                                if view.plugin_catalog.is_none() && !view.scanning_plugins {
                                    view.scan_plugins_async(cx);
                                }
                            } else {
                                view.blur_text_field(cx);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        button(
                            "eff-scan-plugs",
                            Some(REFRESH),
                            if self.scanning_plugins {
                                "Scanning..."
                            } else {
                                "Scan Plugins"
                            },
                            p,
                        )
                        .on_click(cx.listener(|view, _, _, cx| view.scan_plugins_async(cx))),
                    )
                    .child({
                        let ch_id = ch.id;
                        button("eff-import-chain", Some(FOLDER), "Import VST Chain…", p).on_click(
                            cx.listener(move |view, _, _, cx| {
                                view.pick_and_import_vst_chain(ch_id, cx)
                            }),
                        )
                    }),
            );

        // Ordered channel plugin chain
        let chain_section: gpui::AnyElement = if ch.plugins.is_empty() {
            div()
                .px(px(14.0))
                .py(px(16.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_inset)
                .text_size(px(TEXT_CONTROL))
                .text_color(p.text_muted)
                .child("No audio plugins loaded on this channel. Click + Add Plugin to insert VST3, VST2, or CLAP effects.")
                .into_any_element()
        } else {
            let mut rows = div().flex().flex_col().gap(px(6.0));
            for (idx, slot) in ch.plugins.iter().enumerate() {
                rows = rows.child(self.render_plugin_slot_row(id, idx, slot, p, cx));
            }
            rows.into_any_element()
        };

        // Gated scan skeleton (ONLY mounted while `scanning_plugins == true`)
        let scan_skeleton = self.scanning_plugins.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_secondary)
                        .child("Scanning VST3, VST2, and CLAP folders in background..."),
                )
                .child(gated_skeleton_rows("vst", 4, self.scan_nonce, p))
        });

        // Searchable + Add Plugin picker
        let picker = (!self.scanning_plugins && self.plugin_picker_open)
            .then(|| self.render_plugin_picker(id, catalog, p, cx));

        fx_card(p)
            .child(header)
            .child(chain_section)
            .children(scan_skeleton)
            .children(picker)
    }

    fn render_plugin_slot_row(
        &self,
        ch_id: ChannelId,
        idx: usize,
        slot: &PluginSlotState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let slot_id = slot.slot_id;
        let drag_name = slot.name.clone();
        let drag_palette = *p;
        let drop_accent = p.accent;
        let hover_bg = p.bg_hover;
        div()
            .id(ElementId::Name(format!("plug-slot-{slot_id}").into()))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .flex()
            .items_center()
            .gap(px(10.0))
            .cursor_grab()
            .on_drag(
                DragPluginSlot {
                    channel_id: ch_id,
                    slot_id,
                    name: drag_name,
                },
                move |drag, _, _, cx| drag_badge_view(drag.name.clone(), &drag_palette, cx),
            )
            .drag_over::<DragPluginSlot>(move |style, dragged, _, _| {
                if dragged.channel_id == ch_id && dragged.slot_id != slot_id {
                    style.border_2().border_color(drop_accent).bg(hover_bg)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |view, dragged: &DragPluginSlot, _, cx| {
                if dragged.channel_id == ch_id {
                    view.reorder_channel_plugin_to(ch_id, dragged.slot_id, slot_id, cx);
                }
            }))
            .child(
                div()
                    .flex_none()
                    .opacity(0.5)
                    .child(icon(GRIP_VERTICAL, 13.0, p.text_muted)),
            )
            .child(
                div()
                    .w(px(18.0))
                    .text_size(px(TEXT_CAPTION))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child(format!("{}", idx + 1)),
            )
            .child(switch(
                ElementId::Name(format!("plug-en-{slot_id}").into()),
                slot.enabled,
                p.accent,
                p,
                cx,
                move |view, cx| view.toggle_channel_plugin(ch_id, slot_id, cx),
            ))
            .child(format_pill(slot.format, p))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(TEXT_CONTROL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if slot.enabled {
                        p.text_primary
                    } else {
                        p.text_muted
                    })
                    .child(slot.name.clone()),
            )
            .child(
                button(
                    ElementId::Name(format!("plug-ui-{slot_id}").into()),
                    Some(SLIDERS),
                    "Open UI",
                    p,
                )
                .h(px(26.0))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.open_plugin_editor(ch_id, slot_id, cx);
                })),
            )
            .child(
                danger_icon_button(
                    ElementId::Name(format!("plug-rm-{slot_id}").into()),
                    TRASH,
                    p.text_muted,
                    p,
                )
                .size(px(24.0))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.remove_channel_plugin(ch_id, slot_id, cx);
                })),
            )
    }

    fn render_plugin_picker(
        &self,
        ch_id: ChannelId,
        catalog: &[PluginDescriptor],
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let filtered =
            filter_plugin_catalog(catalog, &self.plugin_search, self.plugin_format_filter);

        let mut filters = div().flex().items_center().gap(px(5.0));
        for (fmt, label) in PluginFormatFilter::ALL {
            filters = filters.child(
                toggle_pill(
                    ElementId::Name(format!("plug-flt-{fmt:?}").into()),
                    label,
                    self.plugin_format_filter == fmt,
                    p.accent,
                    p,
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.plugin_format_filter = fmt;
                    cx.notify();
                })),
            );
        }

        let mut list = div()
            .id("eff-plugin-catalog")
            .w_full()
            .max_h(px(240.0))
            .overflow_y_scroll()
            .track_scroll(&self.plugin_catalog_scroll)
            .on_scroll(cx.listener(|view, _, _, cx| {
                clamp_scroll_y(&view.plugin_catalog_scroll);
                cx.stop_propagation();
            }))
            .flex()
            .flex_col()
            .gap(px(4.0));

        if filtered.is_empty() {
            list = list.child(
                div()
                    .py(px(16.0))
                    .text_center()
                    .text_size(px(TEXT_CONTROL))
                    .text_color(p.text_muted)
                    .child(if catalog.is_empty() {
                        "No VST3, VST2, or CLAP plugins found. Add custom folders in Settings and click Scan Plugins."
                    } else {
                        "No plugins match your search."
                    }),
            );
        } else {
            for (idx, desc) in filtered.into_iter().enumerate() {
                let plugin_clone = desc.clone();
                list = list.child(
                    div()
                        .id(ElementId::Name(format!("plug-cat-{idx}").into()))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(RADIUS_CONTROL - 1.0))
                        .bg(p.bg_elevated)
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(p.bg_hover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.add_channel_plugin(ch_id, plugin_clone.clone(), cx);
                        }))
                        .child(format_pill(desc.format, p))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(desc.name.clone()),
                        )
                        .child(
                            div()
                                .max_w(px(160.0))
                                .truncate()
                                .text_size(px(TEXT_CAPTION))
                                .text_color(p.text_muted)
                                .child(desc.vendor.clone()),
                        )
                        .child(icon(PLUS, 14.0, p.accent)),
                );
            }
        }

        div()
            .p(px(12.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(text_input(
                        "eff-plug-search",
                        TextFieldId::PluginSearch,
                        &self.plugin_search,
                        "Search installed plugins by name or vendor (Elgato, MuseFX, ReaPlugs...)",
                        Some(SEARCH),
                        self.focused_field == Some(TextFieldId::PluginSearch),
                        p,
                        cx,
                    )))
                    .child(filters),
            )
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_graph_coordinates_and_nearest_band_map_accurately() {
        assert!((eq_freq_to_norm_x(20.0) - 0.0).abs() < 1e-6);
        assert!((eq_freq_to_norm_x(20_000.0) - 1.0).abs() < 1e-6);
        assert!((eq_db_to_norm_y(0.0) - 0.5).abs() < 1e-6);
        assert!((eq_db_to_norm_y(18.0) - 0.0).abs() < 1e-6);
        assert!((eq_db_to_norm_y(-18.0) - 1.0).abs() < 1e-6);

        let (f, g) = eq_point_to_freq_gain(200.0, 100.0, 400.0, 200.0);
        assert!((f - 632.0).abs() <= 2.0);
        assert!((g - 0.0).abs() < 1e-4);

        let eq = QuickEqPreset::PodcastWarm.to_eq_config();
        assert!(eq.enabled && eq.high_pass.enabled);
        assert!(QuickEqPreset::FpsFootsteps.to_eq_config().enabled);
        assert!(EFFECTS_VOICE_PRESETS
            .iter()
            .any(|(p, _)| *p == VoicePreset::StudioAutoLevel));
        assert!(EFFECTS_VOICE_PRESETS
            .iter()
            .any(|(p, _)| *p == VoicePreset::GamingComms));
        let idx = nearest_eq_band(&eq, eq_freq_to_norm_x(14_000.0), eq_db_to_norm_y(0.0));
        assert_eq!(idx, 7);
    }

    #[test]
    fn plugin_catalog_filter_matches_vendor_name_and_format() {
        let catalog = vec![
            PluginDescriptor {
                id: "1".into(),
                name: "Elgato EQ".into(),
                vendor: "Corsair / Elgato".into(),
                format: PluginFormat::Vst3,
                path: "a.vst3".into(),
            },
            PluginDescriptor {
                id: "2".into(),
                name: "ReaComp".into(),
                vendor: "Cockos".into(),
                format: PluginFormat::Vst2,
                path: "b.dll".into(),
            },
            PluginDescriptor {
                id: "3".into(),
                name: "MONOCORE Gate".into(),
                vendor: "MuseFX".into(),
                format: PluginFormat::Clap,
                path: "c.clap".into(),
            },
        ];
        assert_eq!(
            filter_plugin_catalog(&catalog, "elgato", PluginFormatFilter::All).len(),
            1
        );
        assert_eq!(
            filter_plugin_catalog(&catalog, "", PluginFormatFilter::Clap)[0].name,
            "MONOCORE Gate"
        );
        assert!(filter_plugin_catalog(&catalog, "musefx", PluginFormatFilter::Vst3).is_empty());
    }

    #[test]
    fn spatial_radar_maps_cardinal_directions_and_roundtrips() {
        let (az_front, depth_front) =
            spatial_radar_point_to_azimuth_depth(108.0, 20.0, 216.0, 216.0);
        assert!((az_front - 0.0).abs() <= 1.0);
        assert!(depth_front > 0.9);

        let (az_right, _) = spatial_radar_point_to_azimuth_depth(196.0, 108.0, 216.0, 216.0);
        assert!((az_right - 90.0).abs() <= 1.0);

        let (az_left, _) = spatial_radar_point_to_azimuth_depth(20.0, 108.0, 216.0, 216.0);
        assert!((az_left + 90.0).abs() <= 1.0);

        let (az_back, _) = spatial_radar_point_to_azimuth_depth(108.0, 196.0, 216.0, 216.0);
        assert!((az_back.abs() - 180.0).abs() <= 1.0);

        let (nx, ny) = spatial_azimuth_depth_to_radar_norm(90.0, 1.0);
        assert!((nx - (0.5 + SPATIAL_OUTER_RING_FRAC)).abs() < 1e-4);
        assert!((ny - 0.5).abs() < 1e-4);

        assert_eq!(format_azimuth_deg(0.0), "0° Front");
        assert_eq!(format_azimuth_deg(45.0), "+45° R");
        assert_eq!(format_azimuth_deg(-90.0), "-90° L");
        assert_eq!(format_azimuth_deg(180.0), "180° Back");
    }
}
