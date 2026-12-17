//! Console channel strips (Vertical studio strip & Horizontal single-row rack strip):
//! Voicemeeter-inspired tactile mix route pills, 1 master hardware fader + live stereo VU meter
//! per strip, on-demand per-mix Trims popover, inline rename, source picker, and Pro controls.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui::assets::IconName;
use gpui::{
    canvas, div, img, prelude::*, px, relative, Bounds, Context, Div, ElementId, FontWeight, Hsla,
    IntoElement, MouseButton, MouseDownEvent, Pixels, Stateful,
};

use crate::audio::app_discovery::process_stem;
use crate::audio::app_routing::{classify_virtual_sink, is_virtual_endpoint, VirtualSinkProvider};
use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, AudioSource, ChannelKind, ChannelState, CustomMixState,
    EndpointAppSession, InputChannelMode, MasterBusState, MixColumnId, MixKind, SpatialMode,
};
use crate::system::settings::PotatoAppsDisplay;
use crate::ui::components::app_avatar::{channel_avatar, render_image_for_process};
use crate::ui::components::controls::{
    console_fader, drag_badge_view, icon_button, icon_button_raw, slider_gestures, text_input,
    toggle_pill, DragChannel, SliderHandler, SliderInput, TextFieldId,
};
use crate::ui::components::live_meters::{MeterKey, MeterSource, PeakBadgeVariant};
use crate::ui::design::icons::{
    icon, BROADCAST, CHEVRON_DOWN, CHEVRON_RIGHT, GAMEPAD, GLOBE, GRIP_VERTICAL, HEADPHONES,
    IEM_EARPHONE, LINK, MICROPHONE, MORE, MUSIC, SHIELD_CHECK, SLIDERS, SPARKLES, SPEAKER, UNLINK,
    VOLUME, VOLUME_MUTED,
};
use crate::ui::design::theme::{alpha, parse_hex_color, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_BODY, TEXT_CAPTION, TEXT_CONTROL,
};
use crate::ui::model::{
    app_volume_scalar_to_slider, app_volume_slider_to_scalar, format_db, format_percent,
    gain_db_to_ratio, source_display_name,
};
use crate::ui::overlays::apps_modal::session_clean_display_name;
use crate::ui::overlays::popovers::PopoverKind;
use crate::ui::pages::effects::is_hardware_input_channel;
use crate::ui::state::MixerView;

/// Icon + palette tint for a channel kind (badge background is the tint at low alpha).
pub(crate) fn kind_visual(kind: ChannelKind, p: &Palette) -> (IconName, Hsla) {
    match kind {
        ChannelKind::Mic => (MICROPHONE, p.accent),
        ChannelKind::Aux => (SLIDERS, p.accent),
        ChannelKind::VoiceChat => (HEADPHONES, p.success),
        ChannelKind::Browser => (GLOBE, p.success),
        ChannelKind::Game => (GAMEPAD, p.warn),
        ChannelKind::Sfx => (SPARKLES, p.warn),
        ChannelKind::Music => (MUSIC, p.text_secondary),
        ChannelKind::System => (SPEAKER, p.text_secondary),
        ChannelKind::Custom => (SLIDERS, p.text_secondary),
    }
}

pub(crate) fn kind_badge(kind: ChannelKind, size: f32, p: &Palette) -> Div {
    let (data, tint) = kind_visual(kind, p);
    let radius = (size * 0.24).clamp(5.0, 11.0);
    let icon_size = (size * 0.5).round().max(12.0);
    let (bg_a, border_a) = if p.is_dark {
        (0.14, 0.30)
    } else {
        (0.16, 0.38)
    };
    div()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(radius))
        .bg(alpha(tint, bg_a))
        .border_1()
        .border_color(alpha(tint, border_a))
        .child(icon(data, icon_size, tint))
}

/// A dot marks a channel whose DSP, Spatial/8D, or VST/CLAP plugin chain is actively processing audio.
pub(crate) fn fx_active(ch: &ChannelState) -> bool {
    let d = &ch.dsp_chain;
    let builtin = !d.dsp_bypass
        && (d.anti_feedback.enabled
            || d.eq.enabled
            || d.eq.high_pass.enabled
            || d.noise_suppression.enabled
            || d.de_esser.enabled
            || d.noise_gate.enabled
            || d.compressor.enabled
            || d.limiter.enabled
            || d.spatial.mode != SpatialMode::Off
            || ch.intellipan.enabled);
    builtin || ch.plugins.iter().any(|p| p.enabled)
}

fn eid(prefix: &str, ch: &ChannelState) -> ElementId {
    ElementId::Name(format!("{prefix}-{}", ch.id.0).into())
}

fn input_mode_label(mode: InputChannelMode) -> &'static str {
    match mode {
        InputChannelMode::MonoLeft => "Ch 1",
        InputChannelMode::MonoRight => "Ch 2",
        InputChannelMode::Stereo => "St",
        InputChannelMode::MonoSum => "Mono",
    }
}

fn next_input_mode(mode: InputChannelMode) -> InputChannelMode {
    match mode {
        InputChannelMode::MonoLeft => InputChannelMode::MonoRight,
        InputChannelMode::MonoRight => InputChannelMode::Stereo,
        InputChannelMode::Stereo => InputChannelMode::MonoSum,
        InputChannelMode::MonoSum => InputChannelMode::MonoLeft,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChannelSourceBadge {
    None,
    IsolatedApp,
    EchoSafeApp,
    HardwareInput,
    VirtualLoopback { is_vaio: bool },
}

pub(crate) fn channel_source_badge(
    ch: &ChannelState,
    devices: &[AudioDeviceInfo],
) -> ChannelSourceBadge {
    match &ch.source {
        AudioSource::Application { .. } => {
            if ch.source.is_isolated() {
                ChannelSourceBadge::IsolatedApp
            } else if !ch.route_to_monitor {
                ChannelSourceBadge::EchoSafeApp
            } else {
                ChannelSourceBadge::None
            }
        }
        AudioSource::DefaultInput | AudioSource::InputDevice { .. } => {
            ChannelSourceBadge::HardwareInput
        }
        AudioSource::LoopbackDevice { device_id } => {
            let target = device_id.trim();
            devices
                .iter()
                .find(|d| d.id.trim() == target)
                .filter(|d| is_virtual_endpoint(d))
                .map_or(ChannelSourceBadge::None, |d| {
                    ChannelSourceBadge::VirtualLoopback {
                        is_vaio: classify_virtual_sink(d) == Some(VirtualSinkProvider::Voicemeeter),
                    }
                })
        }
        AudioSource::None | AudioSource::DefaultSystemLoopback => ChannelSourceBadge::None,
    }
}

fn render_source_badge(
    badge: ChannelSourceBadge,
    horizontal: bool,
    p: &Palette,
) -> Option<gpui::AnyElement> {
    match badge {
        ChannelSourceBadge::None => None,
        ChannelSourceBadge::IsolatedApp => Some(
            icon(
                SHIELD_CHECK,
                if horizontal { 10.0 } else { 10.5 },
                p.success,
            )
            .into_any_element(),
        ),
        ChannelSourceBadge::EchoSafeApp => Some(
            div()
                .flex_none()
                .h(px(15.0))
                .px(px(4.5))
                .flex()
                .items_center()
                .rounded(px(RADIUS_PILL))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(p.border_subtle)
                .text_size(px(9.0))
                .font_family(MONO_FONT_FAMILY)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_muted)
                .whitespace_nowrap()
                .child(if horizontal { "Stream-safe" } else { "B1 only" })
                .into_any_element(),
        ),
        ChannelSourceBadge::HardwareInput => {
            Some(icon(MICROPHONE, 10.0, p.text_muted).into_any_element())
        }
        ChannelSourceBadge::VirtualLoopback { is_vaio } => Some(
            div()
                .flex_none()
                .h(px(15.0))
                .px(px(4.5))
                .flex()
                .items_center()
                .rounded(px(RADIUS_PILL))
                .bg(alpha(p.accent, 0.12))
                .text_size(px(9.0))
                .font_family(MONO_FONT_FAMILY)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_accent)
                .whitespace_nowrap()
                .child(if is_vaio { "VAIO" } else { "VIRT" })
                .into_any_element(),
        ),
    }
}

pub(crate) fn potato_source_placeholder(is_hardware: bool) -> &'static str {
    if is_hardware {
        "+ Select Input"
    } else {
        "+ Assign App / Sink"
    }
}

/// Returns a crisp, readable Potato strip title when narrow (`< 156px`) so default Potato
/// strips (`HW Input 2/3`, `VAIO · System`, `VAIO Aux · Voice`, `VAIO 3 · Music`) never
/// collapse into identical `HW In...` / `VAIO...` labels at `1280px`, while preserving the
/// full title at wider widths and keeping custom user names intact.
pub(crate) fn potato_strip_display_name(name: &str, compact: bool) -> String {
    let trimmed = name.trim();
    if !compact {
        return trimmed.to_owned();
    }
    if let Some(rest) = trimmed.strip_prefix("HW ") {
        let rest = rest.trim();
        if !rest.is_empty() {
            return rest.to_owned();
        }
    }
    if trimmed.to_ascii_uppercase().starts_with("VAIO") {
        if let Some((_, role)) = trimmed.split_once('·') {
            let role = role.trim();
            if !role.is_empty() {
                return role.to_owned();
            }
        }
    }
    trimmed.to_owned()
}

/// Resolves live per-app Windows audio sessions belonging to a channel strip.
pub(crate) fn sessions_for_channel<'a>(
    ch: &ChannelState,
    all_channels: &[ChannelState],
    devices: &[AudioDeviceInfo],
    sessions: &'a [EndpointAppSession],
) -> Vec<&'a EndpointAppSession> {
    match &ch.source {
        AudioSource::LoopbackDevice { device_id } => {
            let target = device_id.trim();
            if target.is_empty() {
                return Vec::new();
            }
            sessions
                .iter()
                .filter(|s| s.endpoint_id.trim() == target)
                .collect()
        }
        AudioSource::DefaultSystemLoopback => {
            let Some(default_out_id) = devices
                .iter()
                .find(|d| d.direction == AudioDirection::Output && d.is_default)
                .map(|d| d.id.trim())
                .filter(|id| !id.is_empty())
            else {
                return Vec::new();
            };
            let claimed: HashSet<String> = all_channels
                .iter()
                .filter(|other| other.id != ch.id && !other.hidden)
                .filter_map(|other| match &other.source {
                    AudioSource::Application { process_name, .. } => {
                        let stem = process_stem(process_name);
                        (!stem.is_empty()).then_some(stem)
                    }
                    _ => None,
                })
                .collect();
            sessions
                .iter()
                .filter(|s| {
                    s.endpoint_id.trim() == default_out_id
                        && !claimed.contains(&process_stem(&s.process_name))
                })
                .collect()
        }
        AudioSource::Application {
            process_name,
            isolated_device_id,
            ..
        } => {
            let target_stem = process_stem(process_name);
            if target_stem.is_empty() {
                return Vec::new();
            }
            if let Some(iso) = isolated_device_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                let iso_matches: Vec<&EndpointAppSession> = sessions
                    .iter()
                    .filter(|s| {
                        process_stem(&s.process_name) == target_stem && s.endpoint_id.trim() == iso
                    })
                    .collect();
                if !iso_matches.is_empty() {
                    return iso_matches;
                }
            }
            sessions
                .iter()
                .filter(|s| process_stem(&s.process_name) == target_stem)
                .collect()
        }
        AudioSource::DefaultInput | AudioSource::InputDevice { .. } | AudioSource::None => {
            Vec::new()
        }
    }
}

fn compact_app_icon(sess: &EndpointAppSession, p: &Palette) -> Div {
    if let Some(render_img) = render_image_for_process(&sess.process_name, Some(sess.pid)) {
        return div()
            .flex_none()
            .size(px(14.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(3.0))
            .overflow_hidden()
            .child(img(render_img).size(px(14.0)).rounded(px(3.0)));
    }
    let initial = sess
        .display_name
        .trim()
        .chars()
        .next()
        .or_else(|| sess.process_name.trim().chars().next())
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "A".to_owned());
    div()
        .flex_none()
        .size(px(14.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.5))
        .bg(alpha(p.accent, 0.14))
        .border_1()
        .border_color(alpha(p.accent, 0.28))
        .text_size(px(8.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_accent)
        .child(initial)
}

fn hairline_app_slider(
    id: ElementId,
    ratio: f32,
    fill: Hsla,
    p: &Palette,
    cx: &mut Context<MixerView>,
    on_input: impl Fn(&mut MixerView, SliderInput, &mut Context<MixerView>) + 'static,
) -> Stateful<Div> {
    let ratio = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let handler: SliderHandler = Rc::new(on_input);
    let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let to_ratio = |b: Bounds<Pixels>, pos: gpui::Point<Pixels>| -> Option<f32> {
        let len = b.size.width.as_f32();
        let offset = (pos.x - b.origin.x).as_f32();
        (len > 1.0).then(|| (offset / len).clamp(0.0, 1.0))
    };

    let b_paint = bounds.clone();
    let track = div()
        .absolute()
        .left_0()
        .right_0()
        .top(relative(0.5))
        .mt(px(-1.5))
        .h(px(3.0))
        .rounded(px(RADIUS_PILL))
        .bg(alpha(p.border_strong, if p.is_dark { 0.55 } else { 0.78 }))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(relative(ratio))
                .rounded(px(RADIUS_PILL))
                .bg(fill),
        );
    let thumb = div()
        .size(px(10.0))
        .flex_none()
        .rounded(px(RADIUS_PILL))
        .bg(p.white)
        .border_1()
        .border_color(if p.is_dark {
            alpha(p.text_muted, 0.35)
        } else {
            p.border_strong
        })
        .shadow_sm();
    let anchor = div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(px(0.0))
        .left(relative(ratio))
        .flex()
        .items_center()
        .justify_center()
        .child(thumb);
    let inner = div()
        .relative()
        .size_full()
        .child(track)
        .child(anchor)
        .child(
            canvas(move |b, _, _| b_paint.set(b), |_, _, _, _| {})
                .absolute()
                .size_full(),
        );
    let outer = div()
        .id(id)
        .flex_1()
        .min_w(px(0.0))
        .h(px(14.0))
        .px(px(5.0))
        .cursor_pointer();
    slider_gestures(outer, handler, bounds, to_ratio, cx).child(inner)
}

fn fader_db_scale(
    ticks: &[(&'static str, f32, bool)],
    width_px: f32,
    font_px: f32,
    p: &Palette,
) -> Div {
    let mut scale_inner = div()
        .relative()
        .size_full()
        .text_size(px(font_px))
        .font_family(MONO_FONT_FAMILY)
        .font_features(tabular_nums());
    for &(label, db, emphasize) in ticks {
        let ratio = gain_db_to_ratio(db);
        scale_inner = scale_inner.child(
            div()
                .absolute()
                .right_0()
                .bottom(relative(ratio))
                .mb(px(-5.0))
                .text_color(if emphasize {
                    p.text_secondary
                } else {
                    alpha(p.text_muted, 0.72)
                })
                .font_weight(if emphasize {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(label),
        );
    }
    div()
        .flex_none()
        .w(px(width_px))
        .h_full()
        .py(px(7.0))
        .child(scale_inner)
}

pub(crate) fn potato_bus_rows(
    visible_mixes: &[MixColumnId],
    custom_mixes: &[CustomMixState],
) -> Vec<Vec<MixColumnId>> {
    if visible_mixes.len() < 5 {
        return visible_mixes.chunks(2).map(|c| c.to_vec()).collect();
    }
    let mut hw = Vec::new();
    let mut virt = Vec::new();
    for &col in visible_mixes {
        let is_hw = match col {
            MixColumnId::Monitor => true,
            MixColumnId::Stream => false,
            MixColumnId::Custom { id } => custom_mixes
                .iter()
                .find(|m| m.id == id)
                .is_none_or(|m| m.kind == MixKind::Hardware),
        };
        if is_hw {
            hw.push(col);
        } else {
            virt.push(col);
        }
    }
    if !hw.is_empty() && !virt.is_empty() {
        vec![hw, virt]
    } else {
        visible_mixes.chunks(4).map(|c| c.to_vec()).collect()
    }
}

pub(crate) fn compact_bus_label_for(
    master: &MasterBusState,
    custom_mixes: &[CustomMixState],
    col: MixColumnId,
) -> String {
    let raw = match col {
        MixColumnId::Monitor => {
            let name = master.monitor_display_name();
            if master.voicemeeter_mode && name.eq_ignore_ascii_case("my mix") {
                return "A1".to_owned();
            }
            name
        }
        MixColumnId::Stream => {
            let name = master.stream_display_name();
            if name.eq_ignore_ascii_case("stream mix") {
                return if master.voicemeeter_mode { "B1" } else { "Str" }.to_owned();
            }
            name
        }
        MixColumnId::Custom { id } => custom_mixes
            .iter()
            .find(|m| m.id == id)
            .map_or("Mix", |m| m.name.trim()),
    };
    if raw.chars().count() <= 4 {
        return raw.to_owned();
    }
    if let Some(tok) = raw
        .split(|c: char| c.is_whitespace() || matches!(c, '·' | '-' | ':'))
        .find(|s| !s.is_empty())
    {
        if tok.chars().count() <= 4 {
            return tok.to_owned();
        }
    }
    raw.chars().take(4).collect()
}

/// Locked vertical band metrics for Voicemeeter Potato strips so all 6 strips
/// (3 Hardware + 3 Virtual) share identical ruler-straight Y coordinates across every row.
pub(crate) const POTATO_STRIP_HEADER_H: f32 = 26.0;
pub(crate) const POTATO_STRIP_SOURCE_H: f32 = 28.0;
pub(crate) const POTATO_UPPER_BAY_INLINE_H: f32 = 112.0;
pub(crate) const POTATO_UPPER_BAY_COMPACT_H: f32 = 34.0;
pub(crate) const POTATO_BUS_ROW_H: f32 = 26.0;
pub(crate) const POTATO_BUS_ROW_GAP: f32 = 4.0;
pub(crate) const POTATO_BUS_BAND_H: f32 = POTATO_BUS_ROW_H * 2.0 + POTATO_BUS_ROW_GAP;
pub(crate) const POTATO_READOUT_H: f32 = 24.0;
pub(crate) const POTATO_FOOTER_H: f32 = 30.0;

pub(crate) const fn potato_upper_bay_height(display: PotatoAppsDisplay) -> f32 {
    match display {
        PotatoAppsDisplay::InlineBay => POTATO_UPPER_BAY_INLINE_H,
        PotatoAppsDisplay::CompactPill => POTATO_UPPER_BAY_COMPACT_H,
    }
}

impl MixerView {
    pub(crate) fn compact_bus_chip_label(&self, col: MixColumnId) -> String {
        compact_bus_label_for(&self.state.master, &self.state.custom_mixes, col)
    }

    /// Resolves `(display_label, icon, accent, element_tag)` for any mix column in exact Matrix parity.
    pub(crate) fn mix_column_meta(
        &self,
        col: MixColumnId,
        p: &Palette,
    ) -> (String, IconName, Hsla, String) {
        match col {
            MixColumnId::Monitor => (
                self.state.master.monitor_display_name().to_owned(),
                if self.has_secondary_speakers() {
                    IEM_EARPHONE
                } else {
                    HEADPHONES
                },
                p.accent,
                "mon".to_owned(),
            ),
            MixColumnId::Stream => (
                self.state.master.stream_display_name().to_owned(),
                BROADCAST,
                p.success,
                "str".to_owned(),
            ),
            MixColumnId::Custom { id } => {
                if let Some(mix) = self.state.custom_mixes.iter().find(|m| m.id == id) {
                    (
                        mix.name.clone(),
                        SLIDERS,
                        parse_hex_color(&mix.color_accent, p.accent),
                        id.to_string(),
                    )
                } else {
                    ("Mix".to_owned(), SLIDERS, p.accent, id.to_string())
                }
            }
        }
    }

    /// Tactile Voicemeeter-style illuminated mix assignment button:
    /// - Left-click toggles routing (`toggle_channel_mix_route`)
    /// - Right-click toggles individual per-mix mute when routed (`toggle_channel_mix_mute`)
    fn render_mix_route_chip(
        &self,
        prefix: &str,
        ch: &ChannelState,
        col: MixColumnId,
        compact: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let id = ch.id;
        let (full_lbl, _icon_data, accent, tag) = self.mix_column_meta(col, p);
        let lbl = if compact {
            self.compact_bus_chip_label(col)
        } else {
            full_lbl
        };
        let routed = ch.is_routed_to_mix(col);
        let muted = ch.is_muted_in_mix(col);

        let (bg, border, text_col) = if routed && muted {
            (alpha(p.danger, 0.14), alpha(p.danger, 0.45), p.danger)
        } else if routed {
            (alpha(accent, 0.18), alpha(accent, 0.55), p.text_primary)
        } else {
            (p.bg_inset, p.border_subtle, p.text_muted)
        };
        let hover_bg = if routed && muted {
            alpha(p.danger, 0.22)
        } else if routed {
            alpha(accent, 0.26)
        } else {
            p.bg_hover
        };

        div()
            .id(ElementId::Name(format!("{prefix}-{tag}-{}", id.0).into()))
            .h(px(if compact { 20.0 } else { 22.0 }))
            .px(px(if compact { 2.0 } else { 6.0 }))
            .min_w(px(0.0))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(if compact { 2.0 } else { 4.0 }))
            .rounded(px(RADIUS_CONTROL - 1.0))
            .bg(bg)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, _, _, cx| {
                    cx.stop_propagation();
                    if view.channel(id).is_some_and(|c| c.is_routed_to_mix(col)) {
                        view.toggle_channel_mix_mute(id, col, cx);
                    } else {
                        view.set_channel_mix_routed(id, col, true, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |view, _, _, cx| {
                view.toggle_channel_mix_route(id, col, cx);
            }))
            .map(|d| {
                if routed && muted {
                    d.child(icon(
                        VOLUME_MUTED,
                        if compact { 9.5 } else { 10.5 },
                        p.danger,
                    ))
                } else if compact {
                    d
                } else {
                    d.child(
                        div()
                            .size(px(if routed { 5.5 } else { 4.5 }))
                            .flex_none()
                            .rounded(px(RADIUS_PILL))
                            .bg(if routed {
                                accent
                            } else {
                                alpha(p.text_muted, 0.40)
                            }),
                    )
                }
            })
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .whitespace_nowrap()
                    .text_size(px(if compact { 10.0 } else { 10.5 }))
                    .when(compact, |d| {
                        d.font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                    })
                    .font_weight(if routed {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(text_col)
                    .child(lbl),
            )
    }

    /// On-demand per-mix trims trigger button (`SLIDERS`), showing a subtle dot whenever the
    /// channel's routed mixes have custom per-mix dB offsets or partial mutes.
    fn render_trims_trigger(
        &self,
        id_str: ElementId,
        ch: &ChannelState,
        visible_mixes: &[MixColumnId],
        size_px: f32,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = ch.id;
        let has_offsets = ch.has_custom_mix_offsets(visible_mixes);
        let popover_open =
            matches!(self.popover, Some((PopoverKind::ChannelTrims(cid), _)) if cid == id);
        let active = has_offsets || popover_open;

        Self::popover_opener(
            div()
                .id(id_str)
                .relative()
                .flex_none()
                .size(px(size_px))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .bg(if popover_open {
                    alpha(p.accent, 0.20)
                } else if has_offsets {
                    alpha(p.accent, 0.12)
                } else {
                    p.bg_elevated
                })
                .border_1()
                .border_color(if active {
                    alpha(p.accent, 0.45)
                } else {
                    p.border_subtle
                })
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover))
                .child(icon(
                    SLIDERS,
                    14.0,
                    if active { p.accent } else { p.text_secondary },
                ))
                .when(has_offsets, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(3.0))
                            .right(px(3.0))
                            .size(px(5.0))
                            .rounded(px(RADIUS_PILL))
                            .bg(p.accent),
                    )
                }),
            PopoverKind::ChannelTrims(id),
            cx,
        )
    }

    /// Tactile Vertical Console strip (Voicemeeter-inspired): compact header, source selector,
    /// illuminated mix route chips, recessed 1-fader + stereo VU meter well, Mute All + Trims,
    /// Pro strip tools, and FX pill.
    pub(crate) fn render_channel_card(
        &self,
        ch: &ChannelState,
        card_width: f32,
        visible_mixes: &[MixColumnId],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette();
        let pro = self.is_pro();
        let id = ch.id;
        let selected = self.selected_channel == Some(id);
        let has_routes = ch.has_any_routed_mix(visible_mixes);
        let all_muted = ch.all_routed_muted(visible_mixes);
        let master_gain = ch.master_fader_gain_db(visible_mixes);
        let ch_accent = parse_hex_color(&ch.color_accent, p.accent);
        let fader_fill = if !has_routes {
            alpha(p.text_muted, 0.35)
        } else if all_muted {
            alpha(p.danger, 0.55)
        } else {
            ch_accent
        };
        let notch_color = if !has_routes {
            p.text_muted
        } else if all_muted {
            p.danger
        } else {
            ch_accent
        };

        let renaming = self.focused_field == Some(TextFieldId::ChannelRename(id))
            && !matches!(self.popover, Some((PopoverKind::ChannelMenu(_), _)));
        let ch_name = ch.name.clone();
        let drag_name = ch_name.clone();

        let name_slot: gpui::AnyElement = if renaming {
            div()
                .flex_1()
                .min_w(px(0.0))
                .child(text_input(
                    eid("ch-rename", ch),
                    TextFieldId::ChannelRename(id),
                    &self.rename_draft,
                    "Channel name",
                    None,
                    true,
                    &p,
                    cx,
                ))
                .into_any_element()
        } else {
            let dbl_name = ch_name.clone();
            div()
                .id(eid("ch-name", ch))
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(TEXT_CONTROL))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, ev: &MouseDownEvent, window, cx| {
                        if ev.click_count >= 2 {
                            cx.stop_propagation();
                            window.focus(&view.focus_handle, cx);
                            view.start_channel_rename(id, &dbl_name, cx);
                        }
                    }),
                )
                .child(ch_name)
                .into_any_element()
        };

        let header = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .cursor_grab()
            .child(
                div()
                    .flex_none()
                    .opacity(0.4)
                    .child(icon(GRIP_VERTICAL, 11.0, p.text_muted)),
            )
            .child(channel_avatar(ch, 30.0, &p))
            .child(name_slot)
            .child(Self::popover_opener(
                icon_button_raw(eid("ch-more", ch), MORE, p.text_secondary, &p).size(px(22.0)),
                PopoverKind::ChannelMenu(id),
                cx,
            ));

        let source_label = source_display_name(&ch.source, &self.devices);
        let is_app_bound = matches!(ch.source, AudioSource::Application { .. });
        let is_unassigned = matches!(ch.source, AudioSource::None);
        let source_badge = render_source_badge(channel_source_badge(ch, &self.devices), false, &p);

        let source_pill = Self::popover_opener(
            div()
                .id(eid("ch-source", ch))
                .flex_1()
                .min_w(px(0.0))
                .h(px(24.0))
                .px(px(6.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .rounded(px(RADIUS_CONTROL - 1.0))
                .bg(p.bg_inset)
                .border_1()
                .border_color(if is_app_bound {
                    alpha(p.success, 0.30)
                } else {
                    p.border_subtle
                })
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover))
                .when(is_app_bound, |d| {
                    d.child(
                        div()
                            .size(px(5.0))
                            .flex_none()
                            .rounded(px(RADIUS_PILL))
                            .bg(p.success),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(10.5))
                        .text_color(if is_unassigned {
                            p.text_muted
                        } else {
                            p.text_secondary
                        })
                        .child(source_label),
                )
                .children(source_badge)
                .child(icon(CHEVRON_DOWN, 10.0, p.text_muted)),
            PopoverKind::ChannelSource(id),
            cx,
        );

        let cur_mode = ch.input_mode;
        let source_row = div()
            .h(px(24.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(source_pill)
            .when(pro && is_hardware_input_channel(ch), |d| {
                d.child(
                    toggle_pill(
                        eid("ch-inmode", ch),
                        input_mode_label(cur_mode),
                        cur_mode == InputChannelMode::MonoLeft,
                        p.accent,
                        &p,
                    )
                    .h(px(24.0))
                    .px(px(6.0))
                    .rounded(px(RADIUS_CONTROL - 1.0))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.set_channel_input_mode(id, next_input_mode(cur_mode), cx);
                    })),
                )
            });

        // Tactile mix assignment grid (2-per-row normally, compact 2-row hardware/virtual matrix for 5+ Potato buses).
        let compact_routes = visible_mixes.len() >= 5;
        let route_gap = if compact_routes { 3.0 } else { 4.0 };
        let mut route_grid = div().flex().flex_col().gap(px(route_gap));
        for row_cols in potato_bus_rows(visible_mixes, &self.state.custom_mixes) {
            let mut row = div().flex().items_center().gap(px(route_gap));
            for col in row_cols {
                row = row.child(
                    self.render_mix_route_chip("ch-rt", ch, col, compact_routes, &p, cx)
                        .flex_1(),
                );
            }
            route_grid = route_grid.child(row);
        }

        // Recessed hardware fader well: taper-aligned dB ticks + 1 tall console fader + VU bezel.
        let live_v_meter = self.meter_cache.live_meter(
            MeterKey::ChannelVertical(id),
            MeterSource::Channel(id),
            true,
            cx,
        );
        let scale_ticks = fader_db_scale(
            &[
                ("+12", 12.0_f32, false),
                ("0", 0.0_f32, true),
                ("-12", -12.0_f32, false),
                ("-24", -24.0_f32, false),
                ("-48", -48.0_f32, false),
                ("-∞", -96.0_f32, false),
            ],
            22.0,
            8.5,
            &p,
        );

        let meter_bezel = div()
            .flex_none()
            .h_full()
            .px(px(3.0))
            .py(px(5.0))
            .rounded(px(4.0))
            .bg(p.bg_canvas)
            .border_1()
            .border_color(p.border_subtle)
            .child(live_v_meter);

        let fader_well = div()
            .flex_1()
            .min_h(px(148.0))
            .w_full()
            .px(px(8.0))
            .py(px(10.0))
            .rounded(px(RADIUS_CONTROL + 2.0))
            .bg(p.bg_inset)
            .border_1()
            .border_color(p.border_subtle)
            .flex()
            .flex_row()
            .items_stretch()
            .justify_center()
            .gap(px(9.0))
            .child(scale_ticks)
            .child(div().h_full().child(console_fader(
                eid("ch-master-fdr", ch),
                true,
                gain_db_to_ratio(master_gain),
                gain_db_to_ratio(0.0),
                fader_fill,
                notch_color,
                &p,
                cx,
                move |view, input, cx| view.channel_master_slider_input(id, input, cx),
            )))
            .child(meter_bezel);

        // Readout + Mute All + Per-Mix Trims popover trigger
        let readout = if !has_routes {
            "—".to_owned()
        } else if pro {
            format_db(master_gain)
        } else {
            format_percent(master_gain)
        };

        let mute_all_btn = div()
            .id(eid("ch-mute-all", ch))
            .flex_none()
            .size(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_CONTROL))
            .bg(if all_muted {
                p.muted_surface
            } else {
                p.bg_elevated
            })
            .border_1()
            .border_color(if all_muted {
                p.muted_border
            } else {
                p.border_subtle
            })
            .when(!has_routes, |d| d.opacity(0.45))
            .cursor_pointer()
            .hover(|s| {
                s.bg(if all_muted {
                    alpha(p.danger, 0.24)
                } else {
                    p.bg_hover
                })
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| {
                if view.channel(id).is_some_and(|c| {
                    c.has_any_routed_mix(&view.state.ordered_visible_mix_columns())
                }) {
                    view.toggle_channel_mute_all(id, cx);
                }
            }))
            .child(icon(
                if all_muted { VOLUME_MUTED } else { VOLUME },
                14.0,
                if all_muted {
                    p.danger
                } else {
                    p.text_secondary
                },
            ));

        let level_bar = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(mute_all_btn)
            .child(
                div()
                    .id(eid("ch-master-val", ch))
                    .flex_1()
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_CONTROL))
                    .bg(p.bg_inset)
                    .border_1()
                    .border_color(p.border_subtle)
                    .text_size(px(TEXT_CAPTION))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if !has_routes || all_muted {
                        p.text_muted
                    } else {
                        p.text_primary
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.select_channel(id, cx);
                        view.reset_channel_volumes(id, cx);
                    }))
                    .child(readout),
            )
            .child(self.render_trims_trigger(eid("ch-trims", ch), ch, visible_mixes, 26.0, &p, cx));

        // Compact Pro controls (Mono / Solo / Phase + Trim / Pan / Peak)
        let cur_trim = ch.input_gain_db;
        let cur_pan = ch.pan;
        let pan_label = if cur_pan.abs() < 0.04 {
            "C".to_owned()
        } else if cur_pan < 0.0 {
            format!("L{}", (-cur_pan * 100.0).round() as i32)
        } else {
            format!("R{}", (cur_pan * 100.0).round() as i32)
        };

        let pro_section = pro.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .pt(px(6.0))
                .border_t_1()
                .border_color(p.bg_subtle)
                .child(
                    div()
                        .flex()
                        .gap(px(3.0))
                        .child(
                            toggle_pill(eid("ch-mono", ch), "Mono", ch.mono, p.accent, &p)
                                .flex_1()
                                .h(px(20.0))
                                .px(px(4.0))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.toggle_channel_mono(id, cx)
                                })),
                        )
                        .child(
                            toggle_pill(eid("ch-solo", ch), "Solo", ch.solo, p.warn, &p)
                                .flex_1()
                                .h(px(20.0))
                                .px(px(4.0))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.toggle_channel_solo(id, cx)
                                })),
                        )
                        .child(
                            toggle_pill(eid("ch-phase", ch), "Ø", ch.phase_invert, p.danger, &p)
                                .h(px(20.0))
                                .px(px(6.0))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.toggle_channel_phase(id, cx)
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(3.0))
                        .text_size(px(9.5))
                        .font_family(MONO_FONT_FAMILY)
                        .font_features(tabular_nums())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(1.0))
                                .rounded(px(4.0))
                                .bg(p.bg_inset)
                                .px(px(2.0))
                                .h(px(19.0))
                                .child(
                                    div()
                                        .id(eid("ch-trim-dn", ch))
                                        .px(px(2.0))
                                        .cursor_pointer()
                                        .text_color(p.text_muted)
                                        .hover(|s| s.text_color(p.text_primary))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_input_trim(id, cur_trim - 2.0, cx)
                                        }))
                                        .child("-"),
                                )
                                .child(
                                    div()
                                        .id(eid("ch-trim-val", ch))
                                        .cursor_pointer()
                                        .text_color(if cur_trim.abs() > 0.05 {
                                            p.text_accent
                                        } else {
                                            p.text_secondary
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_input_trim(id, 0.0, cx)
                                        }))
                                        .child(format!("{cur_trim:+.0}")),
                                )
                                .child(
                                    div()
                                        .id(eid("ch-trim-up", ch))
                                        .px(px(2.0))
                                        .cursor_pointer()
                                        .text_color(p.text_muted)
                                        .hover(|s| s.text_color(p.text_primary))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_input_trim(id, cur_trim + 2.0, cx)
                                        }))
                                        .child("+"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(1.0))
                                .rounded(px(4.0))
                                .bg(p.bg_inset)
                                .px(px(2.0))
                                .h(px(19.0))
                                .child(
                                    div()
                                        .id(eid("ch-pan-l", ch))
                                        .px(px(2.0))
                                        .cursor_pointer()
                                        .text_color(p.text_muted)
                                        .hover(|s| s.text_color(p.text_primary))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_pan(id, cur_pan - 0.2, cx)
                                        }))
                                        .child("‹"),
                                )
                                .child(
                                    div()
                                        .id(eid("ch-pan-val", ch))
                                        .cursor_pointer()
                                        .text_color(if cur_pan.abs() > 0.04 {
                                            p.text_accent
                                        } else {
                                            p.text_secondary
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_pan(id, 0.0, cx)
                                        }))
                                        .child(pan_label),
                                )
                                .child(
                                    div()
                                        .id(eid("ch-pan-r", ch))
                                        .px(px(2.0))
                                        .cursor_pointer()
                                        .text_color(p.text_muted)
                                        .hover(|s| s.text_color(p.text_primary))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_pan(id, cur_pan + 0.2, cx)
                                        }))
                                        .child("›"),
                                ),
                        )
                        .child(self.meter_cache.live_peak_badge(
                            id,
                            PeakBadgeVariant::VerticalCard,
                            cx,
                        )),
                )
        });

        let footer = self.render_strip_footer(ch, pro, &p, cx);
        let drag_palette = p;
        let accent = p.accent;
        let hover_bg = p.bg_hover;

        div()
            .id(eid("ch-card", ch))
            .flex_none()
            .w(px(card_width))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(7.0))
            .p(px(10.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if selected {
                p.accent
            } else if all_muted {
                p.muted_border
            } else {
                p.border_default
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _, cx| view.select_channel(id, cx)),
            )
            .on_drag(
                DragChannel {
                    id,
                    name: drag_name,
                },
                move |drag, _, _, cx| drag_badge_view(drag.name.clone(), &drag_palette, cx),
            )
            .drag_over::<DragChannel>(move |style, dragged, _, _| {
                if dragged.id != id {
                    style.border_2().border_color(accent).bg(hover_bg)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |view, dragged: &DragChannel, _, cx| {
                view.reorder_channel_to(dragged.id, id, cx);
            }))
            .child(header)
            .child(source_row)
            .child(route_grid)
            .child(fader_well)
            .child(level_bar)
            .children(pro_section)
            .child(footer)
    }

    /// Calm hairline 1-screen Voicemeeter Potato input strip with ruler-straight horizontal
    /// alignment across all Hardware and Virtual strips.
    pub(crate) fn render_potato_channel_strip(
        &self,
        ch: &ChannelState,
        visible_mixes: &[MixColumnId],
        card_w: f32,
        is_hardware: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette();
        let id = ch.id;
        let selected = self.selected_channel == Some(id);
        let has_routes = ch.has_any_routed_mix(visible_mixes);
        let all_muted = ch.all_routed_muted(visible_mixes);
        let master_gain = ch.master_fader_gain_db(visible_mixes);
        let ch_accent = parse_hex_color(&ch.color_accent, p.accent);
        let fader_fill = if !has_routes {
            alpha(p.text_muted, 0.30)
        } else if all_muted {
            alpha(p.danger, 0.50)
        } else {
            alpha(ch_accent, 0.82)
        };
        let notch_color = if !has_routes {
            p.text_muted
        } else if all_muted {
            p.danger
        } else {
            ch_accent
        };

        let renaming = self.focused_field == Some(TextFieldId::ChannelRename(id))
            && !matches!(self.popover, Some((PopoverKind::ChannelMenu(_), _)));
        let compact = card_w < 156.0;
        let ch_name = ch.name.clone();
        let drag_name = ch_name.clone();
        let display_name = potato_strip_display_name(&ch_name, compact);

        let name_slot: gpui::AnyElement = if renaming {
            div()
                .flex_1()
                .min_w(px(0.0))
                .child(
                    text_input(
                        eid("potato-ch-rename", ch),
                        TextFieldId::ChannelRename(id),
                        &self.rename_draft,
                        "Channel name",
                        None,
                        true,
                        &p,
                        cx,
                    )
                    .h(px(24.0))
                    .px(px(6.0))
                    .text_size(px(11.5)),
                )
                .into_any_element()
        } else {
            let dbl_name = ch_name.clone();
            div()
                .id(eid("potato-ch-name", ch))
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(if compact { 11.5 } else { 12.0 }))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, ev: &MouseDownEvent, window, cx| {
                        if ev.click_count >= 2 {
                            cx.stop_propagation();
                            window.focus(&view.focus_handle, cx);
                            view.start_channel_rename(id, &dbl_name, cx);
                        }
                    }),
                )
                .child(display_name)
                .into_any_element()
        };

        let header = div()
            .flex_none()
            .h(px(POTATO_STRIP_HEADER_H))
            .flex()
            .items_center()
            .gap(px(if compact { 4.0 } else { 5.0 }))
            .cursor_grab()
            .child(channel_avatar(ch, if compact { 18.0 } else { 20.0 }, &p))
            .child(name_slot)
            .child(Self::popover_opener(
                icon_button_raw(eid("potato-ch-more", ch), MORE, p.text_muted, &p)
                    .size(px(if compact { 18.0 } else { 22.0 })),
                PopoverKind::ChannelMenu(id),
                cx,
            ));

        let is_unassigned = matches!(ch.source, AudioSource::None);
        let is_app_bound = matches!(ch.source, AudioSource::Application { .. });
        let source_text = if is_unassigned {
            if compact && !is_hardware {
                "+ Assign App".to_owned()
            } else {
                potato_source_placeholder(is_hardware).to_owned()
            }
        } else {
            source_display_name(&ch.source, &self.devices)
        };
        let compact_badge: Option<gpui::AnyElement> = match channel_source_badge(ch, &self.devices)
        {
            ChannelSourceBadge::IsolatedApp => {
                Some(icon(SHIELD_CHECK, 10.0, p.success).into_any_element())
            }
            ChannelSourceBadge::EchoSafeApp => Some(
                div()
                    .flex_none()
                    .h(px(16.0))
                    .px(px(4.5))
                    .flex()
                    .items_center()
                    .rounded(px(RADIUS_PILL))
                    .bg(p.bg_elevated)
                    .text_size(px(8.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_muted)
                    .whitespace_nowrap()
                    .child("B1")
                    .into_any_element(),
            ),
            ChannelSourceBadge::VirtualLoopback { is_vaio } => Some(
                div()
                    .flex_none()
                    .h(px(16.0))
                    .px(px(4.5))
                    .flex()
                    .items_center()
                    .rounded(px(RADIUS_PILL))
                    .bg(alpha(p.accent, 0.12))
                    .text_size(px(8.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_accent)
                    .whitespace_nowrap()
                    .child(if is_vaio { "VAIO" } else { "VIRT" })
                    .into_any_element(),
            ),
            ChannelSourceBadge::None | ChannelSourceBadge::HardwareInput => None,
        };

        // Full-width borderless source selector (input mode badge lives in the fixed upper bay
        // below so long device names never clip adjacent controls).
        let source_row = div()
            .flex_none()
            .h(px(POTATO_STRIP_SOURCE_H))
            .w_full()
            .overflow_hidden()
            .flex()
            .items_center()
            .child(Self::popover_opener(
                div()
                    .id(eid("potato-ch-source", ch))
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(POTATO_STRIP_SOURCE_H))
                    .px(px(if compact { 6.0 } else { 7.0 }))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(alpha(p.bg_inset, 0.88))
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .when(is_app_bound, |d| {
                        d.child(
                            div()
                                .size(px(5.0))
                                .flex_none()
                                .rounded(px(RADIUS_PILL))
                                .bg(p.success),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(if compact { 10.0 } else { 10.5 }))
                            .text_color(if is_unassigned {
                                p.text_muted
                            } else {
                                p.text_secondary
                            })
                            .child(source_text),
                    )
                    .children(compact_badge)
                    .child(icon(CHEVRON_DOWN, 10.0, p.text_muted)),
                PopoverKind::ChannelSource(id),
                cx,
            ));

        let apps_display = self.settings.potato_apps_display;
        let bay_h = potato_upper_bay_height(apps_display);
        let cur_mode = ch.input_mode;
        let show_hw_mode = is_hardware && !is_unassigned && is_hardware_input_channel(ch);

        let upper_bay: Div = if !is_hardware {
            let strip_sessions = sessions_for_channel(
                ch,
                &self.state.channels,
                &self.devices,
                &self.endpoint_sessions,
            );
            let app_count = strip_sessions.len();
            match apps_display {
                PotatoAppsDisplay::CompactPill => {
                    let pill_label = if app_count == 0 {
                        "No active apps".to_owned()
                    } else if app_count == 1 {
                        "1 active app".to_owned()
                    } else {
                        format!("Apps ({app_count})")
                    };
                    div()
                        .flex_none()
                        .h(px(bay_h))
                        .w_full()
                        .overflow_hidden()
                        .child(
                            div()
                                .id(eid("potato-apps-pill", ch))
                                .size_full()
                                .px(px(8.0))
                                .rounded(px(RADIUS_CONTROL))
                                .bg(alpha(p.bg_inset, 0.68))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .cursor_pointer()
                                .hover(|s| s.bg(p.bg_hover))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.open_apps_modal(id, cx);
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .flex_none()
                                                .size(px(6.0))
                                                .rounded(px(RADIUS_PILL))
                                                .bg(if app_count > 0 {
                                                    p.success
                                                } else {
                                                    alpha(p.text_muted, 0.45)
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .text_size(px(10.5))
                                                .font_features(tabular_nums())
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if app_count > 0 {
                                                    p.text_primary
                                                } else {
                                                    p.text_muted
                                                })
                                                .child(pill_label),
                                        ),
                                )
                                .child(icon(CHEVRON_RIGHT, 11.0, p.text_muted)),
                        )
                }
                PotatoAppsDisplay::InlineBay => {
                    let bay_header = div()
                        .flex_none()
                        .h(px(20.0))
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(9.0))
                                        .font_family(MONO_FONT_FAMILY)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_muted)
                                        .child("APPS"),
                                )
                                .when(app_count > 0, |d| {
                                    d.child(
                                        div()
                                            .px(px(4.0))
                                            .rounded(px(RADIUS_PILL))
                                            .bg(alpha(p.accent, 0.14))
                                            .text_size(px(8.5))
                                            .font_family(MONO_FONT_FAMILY)
                                            .font_features(tabular_nums())
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.text_accent)
                                            .child(format!("{app_count}")),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id(eid("potato-apps-open", ch))
                                .flex_none()
                                .h(px(18.0))
                                .px(px(5.0))
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .text_size(px(9.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_muted)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.open_apps_modal(id, cx);
                                }))
                                .child("Open")
                                .child(icon(CHEVRON_RIGHT, 9.5, p.text_muted)),
                        );

                    let body: gpui::AnyElement = if strip_sessions.is_empty() {
                        div()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.0))
                            .text_color(p.text_muted)
                            .child("No active apps")
                            .into_any_element()
                    } else {
                        let mut list = div()
                            .id(eid("potato-apps", ch))
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .overflow_y_scroll();
                        for (idx, sess) in strip_sessions.into_iter().enumerate() {
                            let cur_vol = sess.volume.clamp(0.0, 1.0);
                            let ui_pos = app_volume_scalar_to_slider(cur_vol);
                            let muted = sess.muted;
                            let ep_vol = sess.endpoint_id.clone();
                            let proc_vol = sess.process_name.clone();
                            let pid_vol = sess.pid;
                            let ep_mute = sess.endpoint_id.clone();
                            let proc_mute = sess.process_name.clone();
                            let pid_mute = sess.pid;
                            let clean_name = session_clean_display_name(sess);
                            let pct = format!("{}%", (ui_pos * 100.0).round() as u32);
                            let row = div()
                                .w_full()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(compact_app_icon(sess, &p))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .truncate()
                                                .whitespace_nowrap()
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(if muted {
                                                    p.text_muted
                                                } else {
                                                    p.text_primary
                                                })
                                                .child(clean_name),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .text_size(px(8.5))
                                                .font_family(MONO_FONT_FAMILY)
                                                .font_features(tabular_nums())
                                                .text_color(p.text_muted)
                                                .child(pct),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(hairline_app_slider(
                                            ElementId::Name(
                                                format!(
                                                    "potato-app-vol-{}-{}-{}",
                                                    id.0, sess.pid, idx
                                                )
                                                .into(),
                                            ),
                                            ui_pos,
                                            if muted {
                                                alpha(p.text_muted, 0.55)
                                            } else {
                                                alpha(p.accent, 0.80)
                                            },
                                            &p,
                                            cx,
                                            move |view, input, cx| {
                                                let next_pos = match input {
                                                    SliderInput::Set(v) => v.clamp(0.0, 1.0),
                                                    SliderInput::Step(d) => {
                                                        (ui_pos + d * 0.05).clamp(0.0, 1.0)
                                                    }
                                                    SliderInput::Reset => 1.0,
                                                };
                                                view.set_app_session_volume(
                                                    ep_vol.clone(),
                                                    proc_vol.clone(),
                                                    Some(pid_vol),
                                                    app_volume_slider_to_scalar(next_pos),
                                                    cx,
                                                );
                                            },
                                        ))
                                        .child(
                                            div()
                                                .id(ElementId::Name(
                                                    format!(
                                                        "potato-app-mute-{}-{}-{}",
                                                        id.0, sess.pid, idx
                                                    )
                                                    .into(),
                                                ))
                                                .flex_none()
                                                .size(px(18.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded(px(4.0))
                                                .bg(if muted {
                                                    alpha(p.danger, 0.16)
                                                } else {
                                                    alpha(p.bg_elevated, 0.0)
                                                })
                                                .cursor_pointer()
                                                .hover(move |s| {
                                                    s.bg(if muted {
                                                        alpha(p.danger, 0.24)
                                                    } else {
                                                        p.bg_hover
                                                    })
                                                })
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation()
                                                })
                                                .on_click(cx.listener(move |view, _, _, cx| {
                                                    view.toggle_app_session_mute(
                                                        ep_mute.clone(),
                                                        proc_mute.clone(),
                                                        Some(pid_mute),
                                                        cx,
                                                    );
                                                }))
                                                .child(icon(
                                                    if muted { VOLUME_MUTED } else { VOLUME },
                                                    10.5,
                                                    if muted { p.danger } else { p.text_muted },
                                                )),
                                        ),
                                );
                            list = list.child(row);
                        }
                        list.into_any_element()
                    };

                    div()
                        .flex_none()
                        .h(px(bay_h))
                        .w_full()
                        .overflow_hidden()
                        .rounded(px(RADIUS_CONTROL))
                        .bg(alpha(p.bg_inset, 0.60))
                        .px(px(if compact { 6.0 } else { 7.0 }))
                        .py(px(5.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(bay_header)
                        .child(body)
                }
            }
        } else {
            // Hardware input upper bay: locked to identical height as Virtual strips for
            // ruler-straight alignment. Holds input channel mode (Ch 1/Ch 2/St/Mono), Trim & Pan.
            let cur_trim = ch.input_gain_db;
            let cur_pan = ch.pan;
            let pan_label = if cur_pan.abs() < 0.04 {
                "C".to_owned()
            } else if cur_pan < 0.0 {
                format!("L{}", (-cur_pan * 100.0).round() as i32)
            } else {
                format!("R{}", (cur_pan * 100.0).round() as i32)
            };
            let mode_badge = show_hw_mode.then(|| {
                let is_active = cur_mode == InputChannelMode::MonoLeft;
                div()
                    .id(eid("potato-ch-inmode", ch))
                    .flex_none()
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(4.0))
                    .bg(if is_active {
                        alpha(p.accent, 0.20)
                    } else {
                        p.bg_elevated
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(9.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if is_active {
                        p.text_accent
                    } else {
                        p.text_secondary
                    })
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .hover(move |s| {
                        s.bg(if is_active {
                            alpha(p.accent, 0.28)
                        } else {
                            p.bg_hover
                        })
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.set_channel_input_mode(id, next_input_mode(cur_mode), cx);
                    }))
                    .child(input_mode_label(cur_mode))
            });

            match apps_display {
                PotatoAppsDisplay::CompactPill => div()
                    .flex_none()
                    .h(px(bay_h))
                    .w_full()
                    .overflow_hidden()
                    .rounded(px(RADIUS_CONTROL))
                    .bg(alpha(p.bg_inset, 0.60))
                    .px(px(7.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(5.0))
                    .map(|d| {
                        if is_unassigned {
                            d.justify_center().child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(p.text_muted)
                                    .child("No input"),
                            )
                        } else {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .children(mode_badge)
                                    .when(ch.phase_invert, |d| {
                                        d.child(
                                            div()
                                                .px(px(4.0))
                                                .h(px(18.0))
                                                .rounded(px(4.0))
                                                .bg(alpha(p.danger, 0.16))
                                                .flex()
                                                .items_center()
                                                .text_size(px(9.0))
                                                .font_family(MONO_FONT_FAMILY)
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(p.danger)
                                                .child("Ø"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .id(eid("potato-hw-trim-compact", ch))
                                    .px(px(5.0))
                                    .h(px(20.0))
                                    .rounded(px(4.0))
                                    .flex()
                                    .items_center()
                                    .text_size(px(9.5))
                                    .font_family(MONO_FONT_FAMILY)
                                    .font_features(tabular_nums())
                                    .text_color(if cur_trim.abs() > 0.05 {
                                        p.text_accent
                                    } else {
                                        p.text_muted
                                    })
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.bg_hover))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.set_channel_input_trim(id, 0.0, cx);
                                    }))
                                    .child(format!("{cur_trim:+.0} dB")),
                            )
                        }
                    }),
                PotatoAppsDisplay::InlineBay => {
                    let hw_header = div()
                        .flex_none()
                        .h(px(20.0))
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(9.0))
                                .font_family(MONO_FONT_FAMILY)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_muted)
                                .child("INPUT"),
                        )
                        .children(mode_badge);

                    let hw_body: gpui::AnyElement = if is_unassigned {
                        Self::popover_opener(
                            div()
                                .id(eid("potato-hw-empty", ch))
                                .flex_1()
                                .min_h(px(0.0))
                                .w_full()
                                .rounded(px(4.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(10.0))
                                .text_color(p.text_muted)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.bg_hover).text_color(p.text_secondary))
                                .child("No input selected"),
                            PopoverKind::ChannelSource(id),
                            cx,
                        )
                        .into_any_element()
                    } else {
                        let trim_text = if compact {
                            format!("{cur_trim:+.0}dB")
                        } else {
                            format!("{cur_trim:+.0} dB")
                        };
                        let trim_row = div()
                            .w_full()
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(if compact { 2.0 } else { 4.0 }))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(if compact { 9.5 } else { 10.0 }))
                                    .text_color(p.text_muted)
                                    .child("Trim"),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .h(px(if compact { 20.0 } else { 22.0 }))
                                    .px(px(if compact { 2.0 } else { 3.0 }))
                                    .rounded(px(4.0))
                                    .bg(p.bg_surface)
                                    .flex()
                                    .items_center()
                                    .gap(px(if compact { 1.0 } else { 2.0 }))
                                    .font_family(MONO_FONT_FAMILY)
                                    .font_features(tabular_nums())
                                    .text_size(px(if compact { 9.0 } else { 9.5 }))
                                    .child(
                                        div()
                                            .id(eid("potato-trim-dn", ch))
                                            .px(px(if compact { 3.5 } else { 4.0 }))
                                            .cursor_pointer()
                                            .text_color(p.text_muted)
                                            .hover(|s| s.text_color(p.text_primary))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.set_channel_input_trim(id, cur_trim - 2.0, cx);
                                            }))
                                            .child("-"),
                                    )
                                    .child(
                                        div()
                                            .id(eid("potato-trim-val", ch))
                                            .px(px(1.5))
                                            .whitespace_nowrap()
                                            .cursor_pointer()
                                            .text_color(if cur_trim.abs() > 0.05 {
                                                p.text_accent
                                            } else {
                                                p.text_secondary
                                            })
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.set_channel_input_trim(id, 0.0, cx);
                                            }))
                                            .child(trim_text),
                                    )
                                    .child(
                                        div()
                                            .id(eid("potato-trim-up", ch))
                                            .px(px(if compact { 3.5 } else { 4.0 }))
                                            .cursor_pointer()
                                            .text_color(p.text_muted)
                                            .hover(|s| s.text_color(p.text_primary))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.set_channel_input_trim(id, cur_trim + 2.0, cx);
                                            }))
                                            .child("+"),
                                    ),
                            );

                        let pan_row = div()
                            .w_full()
                            .h(px(22.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(if compact { 2.0 } else { 4.0 }))
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(if compact { 9.5 } else { 10.0 }))
                                    .text_color(p.text_muted)
                                    .child("Pan"),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .gap(px(if compact { 3.0 } else { 4.0 }))
                                    .child(
                                        div()
                                            .h(px(if compact { 20.0 } else { 22.0 }))
                                            .px(px(if compact { 2.0 } else { 3.0 }))
                                            .rounded(px(4.0))
                                            .bg(p.bg_surface)
                                            .flex()
                                            .items_center()
                                            .gap(px(if compact { 1.0 } else { 2.0 }))
                                            .font_family(MONO_FONT_FAMILY)
                                            .font_features(tabular_nums())
                                            .text_size(px(if compact { 9.0 } else { 9.5 }))
                                            .child(
                                                div()
                                                    .id(eid("potato-pan-l", ch))
                                                    .px(px(3.0))
                                                    .cursor_pointer()
                                                    .text_color(p.text_muted)
                                                    .hover(|s| s.text_color(p.text_primary))
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(cx.listener(move |view, _, _, cx| {
                                                        view.set_channel_pan(id, cur_pan - 0.2, cx);
                                                    }))
                                                    .child("‹"),
                                            )
                                            .child(
                                                div()
                                                    .id(eid("potato-pan-val", ch))
                                                    .px(px(1.5))
                                                    .whitespace_nowrap()
                                                    .cursor_pointer()
                                                    .text_color(if cur_pan.abs() > 0.04 {
                                                        p.text_accent
                                                    } else {
                                                        p.text_secondary
                                                    })
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(cx.listener(move |view, _, _, cx| {
                                                        view.set_channel_pan(id, 0.0, cx);
                                                    }))
                                                    .child(pan_label),
                                            )
                                            .child(
                                                div()
                                                    .id(eid("potato-pan-r", ch))
                                                    .px(px(3.0))
                                                    .cursor_pointer()
                                                    .text_color(p.text_muted)
                                                    .hover(|s| s.text_color(p.text_primary))
                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                        cx.stop_propagation()
                                                    })
                                                    .on_click(cx.listener(move |view, _, _, cx| {
                                                        view.set_channel_pan(id, cur_pan + 0.2, cx);
                                                    }))
                                                    .child("›"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(eid("potato-phase", ch))
                                            .flex_none()
                                            .size(px(if compact { 20.0 } else { 22.0 }))
                                            .rounded(px(4.0))
                                            .bg(if ch.phase_invert {
                                                alpha(p.danger, 0.18)
                                            } else {
                                                p.bg_surface
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(9.5))
                                            .font_family(MONO_FONT_FAMILY)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(if ch.phase_invert {
                                                p.danger
                                            } else {
                                                p.text_muted
                                            })
                                            .cursor_pointer()
                                            .hover(|s| s.bg(p.bg_hover))
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation()
                                            })
                                            .on_click(cx.listener(move |view, _, _, cx| {
                                                view.toggle_channel_phase(id, cx);
                                            }))
                                            .child("Ø"),
                                    ),
                            );

                        div()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap(px(8.0))
                            .child(trim_row)
                            .child(pan_row)
                            .into_any_element()
                    };

                    div()
                        .flex_none()
                        .h(px(bay_h))
                        .w_full()
                        .overflow_hidden()
                        .rounded(px(RADIUS_CONTROL))
                        .bg(alpha(p.bg_inset, 0.60))
                        .px(px(if compact { 6.0 } else { 7.0 }))
                        .py(px(5.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(hw_header)
                        .child(hw_body)
                }
            }
        };

        let mut hw_cols = Vec::new();
        let mut virt_cols = Vec::new();
        for &col in visible_mixes {
            let is_hw = match col {
                MixColumnId::Monitor => true,
                MixColumnId::Stream => false,
                MixColumnId::Custom { id: mix_id } => self
                    .state
                    .custom_mixes
                    .iter()
                    .find(|m| m.id == mix_id)
                    .is_some_and(|m| m.kind == MixKind::Hardware),
            };
            if is_hw {
                hw_cols.push(col);
            } else {
                virt_cols.push(col);
            }
        }

        let make_bus_row = |cols: &[MixColumnId], is_hw_row: bool, cx: &mut Context<Self>| {
            let row_accent = if is_hw_row { p.accent } else { p.success };
            let mut row = div()
                .flex_none()
                .h(px(POTATO_BUS_ROW_H))
                .flex()
                .items_center()
                .gap(px(if compact { 2.5 } else { 4.0 }));
            for &col in cols {
                let (_, _, _, tag) = self.mix_column_meta(col, &p);
                let lbl = self.compact_bus_chip_label(col);
                let routed = ch.is_routed_to_mix(col);
                let muted = ch.is_muted_in_mix(col);
                let (bg, text_col, hover_bg) = if routed && muted {
                    (alpha(p.danger, 0.18), p.danger, alpha(p.danger, 0.26))
                } else if routed {
                    (
                        alpha(row_accent, 0.22),
                        p.text_primary,
                        alpha(row_accent, 0.32),
                    )
                } else {
                    (alpha(p.bg_inset, 0.85), p.text_muted, p.bg_hover)
                };
                row = row.child(
                    div()
                        .id(ElementId::Name(
                            format!("potato-ch-rt-{tag}-{}", id.0).into(),
                        ))
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(POTATO_BUS_ROW_H))
                        .px(px(if compact { 1.0 } else { 2.0 }))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_CONTROL - 1.0))
                        .bg(bg)
                        .text_size(px(if compact { 9.5 } else { 10.5 }))
                        .font_family(MONO_FONT_FAMILY)
                        .font_features(tabular_nums())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(text_col)
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |view, _, _, cx| {
                                cx.stop_propagation();
                                if view.channel(id).is_some_and(|c| c.is_routed_to_mix(col)) {
                                    view.toggle_channel_mix_mute(id, col, cx);
                                } else {
                                    view.set_channel_mix_routed(id, col, true, cx);
                                }
                            }),
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_channel_mix_route(id, col, cx);
                        }))
                        .child(lbl),
                );
            }
            row
        };

        let mut bus_matrix = div()
            .flex_none()
            .h(px(POTATO_BUS_BAND_H))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(POTATO_BUS_ROW_GAP));
        if !hw_cols.is_empty() {
            bus_matrix = bus_matrix.child(make_bus_row(&hw_cols, true, cx));
        }
        if !virt_cols.is_empty() {
            bus_matrix = bus_matrix.child(make_bus_row(&virt_cols, false, cx));
        }

        let live_v_meter = self.meter_cache.live_meter(
            MeterKey::ChannelVertical(id),
            MeterSource::Channel(id),
            true,
            cx,
        );
        let scale_ticks = fader_db_scale(
            &[
                ("+12", 12.0_f32, false),
                ("0", 0.0_f32, true),
                ("-12", -12.0_f32, false),
                ("-24", -24.0_f32, false),
                ("-48", -48.0_f32, false),
            ],
            22.0,
            8.5,
            &p,
        );
        let meter_lane = div()
            .flex_none()
            .h_full()
            .px(px(2.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(alpha(p.bg_canvas, 0.72))
            .child(live_v_meter);

        let fader_well = div()
            .flex_1()
            .min_h(px(156.0))
            .w_full()
            .px(px(6.0))
            .py(px(10.0))
            .rounded(px(RADIUS_CONTROL + 1.0))
            .bg(alpha(p.bg_inset, 0.52))
            .flex()
            .flex_row()
            .items_stretch()
            .justify_center()
            .gap(px(8.0))
            .child(scale_ticks)
            .child(div().h_full().child(console_fader(
                eid("potato-ch-fdr", ch),
                true,
                gain_db_to_ratio(master_gain),
                gain_db_to_ratio(0.0),
                fader_fill,
                notch_color,
                &p,
                cx,
                move |view, input, cx| view.channel_master_slider_input(id, input, cx),
            )))
            .child(meter_lane);

        let readout = if !has_routes {
            "—".to_owned()
        } else {
            format_db(master_gain)
        };
        let readout_pill = div()
            .id(eid("potato-ch-val", ch))
            .flex_none()
            .w_full()
            .h(px(POTATO_READOUT_H))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_CONTROL - 1.0))
            .bg(alpha(p.bg_inset, 0.72))
            .text_size(px(10.5))
            .font_family(MONO_FONT_FAMILY)
            .font_features(tabular_nums())
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if !has_routes || all_muted {
                p.text_muted
            } else {
                p.text_primary
            })
            .cursor_pointer()
            .hover(|s| s.bg(p.bg_hover))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| {
                view.select_channel(id, cx);
                view.reset_channel_volumes(id, cx);
            }))
            .child(readout);

        let mute_btn = div()
            .id(eid("potato-ch-mute", ch))
            .flex_1()
            .min_w(px(0.0))
            .h(px(POTATO_FOOTER_H))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_CONTROL))
            .bg(if all_muted {
                alpha(p.danger, 0.20)
            } else {
                p.bg_elevated
            })
            .text_size(px(if compact { 10.0 } else { 10.5 }))
            .font_family(MONO_FONT_FAMILY)
            .font_weight(FontWeight::BOLD)
            .text_color(if all_muted {
                p.danger
            } else {
                p.text_secondary
            })
            .when(!has_routes, |d| d.opacity(0.45))
            .cursor_pointer()
            .hover(|s| {
                s.bg(if all_muted {
                    alpha(p.danger, 0.28)
                } else {
                    p.bg_hover
                })
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| {
                if view.channel(id).is_some_and(|c| {
                    c.has_any_routed_mix(&view.state.ordered_visible_mix_columns())
                }) {
                    view.toggle_channel_mute_all(id, cx);
                }
            }))
            .child("M");

        let solo_btn = div()
            .id(eid("potato-ch-solo", ch))
            .flex_1()
            .min_w(px(0.0))
            .h(px(POTATO_FOOTER_H))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_CONTROL))
            .bg(if ch.solo {
                alpha(p.warn, 0.22)
            } else {
                p.bg_elevated
            })
            .text_size(px(if compact { 10.0 } else { 10.5 }))
            .font_family(MONO_FONT_FAMILY)
            .font_weight(FontWeight::BOLD)
            .text_color(if ch.solo { p.warn } else { p.text_secondary })
            .cursor_pointer()
            .hover(|s| {
                s.bg(if ch.solo {
                    alpha(p.warn, 0.30)
                } else {
                    p.bg_hover
                })
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| view.toggle_channel_solo(id, cx)))
            .child("S");

        let mono_btn = is_hardware.then(|| {
            div()
                .id(eid("potato-ch-mono", ch))
                .flex_none()
                .h(px(POTATO_FOOTER_H))
                .px(px(if compact { 5.0 } else { 6.0 }))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .bg(if ch.mono {
                    alpha(p.accent, 0.22)
                } else {
                    p.bg_elevated
                })
                .text_size(px(9.0))
                .font_family(MONO_FONT_FAMILY)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if ch.mono {
                    p.text_accent
                } else {
                    p.text_secondary
                })
                .whitespace_nowrap()
                .cursor_pointer()
                .hover(|s| {
                    s.bg(if ch.mono {
                        alpha(p.accent, 0.30)
                    } else {
                        p.bg_hover
                    })
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, _, cx| view.toggle_channel_mono(id, cx)))
                .child("Mono")
        });

        let fx_on = fx_active(ch);
        let fx_btn = div()
            .id(eid("potato-ch-fx", ch))
            .flex_1()
            .min_w(px(0.0))
            .h(px(POTATO_FOOTER_H))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_CONTROL))
            .bg(if fx_on {
                alpha(p.accent, 0.22)
            } else {
                p.bg_elevated
            })
            .text_size(px(if compact { 10.0 } else { 10.5 }))
            .font_family(MONO_FONT_FAMILY)
            .font_weight(FontWeight::BOLD)
            .text_color(if fx_on {
                p.text_accent
            } else {
                p.text_secondary
            })
            .cursor_pointer()
            .hover(|s| {
                s.bg(if fx_on {
                    alpha(p.accent, 0.30)
                } else {
                    p.bg_hover
                })
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| view.open_fx(id, cx)))
            .child("FX");

        let btn_row = div()
            .flex_none()
            .h(px(POTATO_FOOTER_H))
            .flex()
            .items_center()
            .gap(px(if compact { 3.0 } else { 4.0 }))
            .child(mute_btn)
            .child(solo_btn)
            .children(mono_btn)
            .child(fx_btn);

        let bottom_footer = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(readout_pill)
            .child(btn_row);

        let drag_palette = p;
        let accent = p.accent;
        let hover_bg = p.bg_hover;

        div()
            .id(eid("potato-ch-card", ch))
            .relative()
            .flex_none()
            .w(px(card_w))
            .h_full()
            .min_h(px(0.0))
            .p(px(if compact { 7.0 } else { 8.0 }))
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .rounded(px(RADIUS_CARD - 2.0))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if selected {
                alpha(p.accent, 0.45)
            } else if all_muted {
                alpha(p.danger, 0.32)
            } else {
                p.border_subtle
            })
            .when(selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(2.0))
                        .bg(p.accent),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _, cx| view.select_channel(id, cx)),
            )
            .on_drag(
                DragChannel {
                    id,
                    name: drag_name,
                },
                move |drag, _, _, cx| drag_badge_view(drag.name.clone(), &drag_palette, cx),
            )
            .drag_over::<DragChannel>(move |style, dragged, _, _| {
                if dragged.id != id {
                    style.border_2().border_color(accent).bg(hover_bg)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |view, dragged: &DragChannel, _, cx| {
                view.reorder_channel_to(dragged.id, id, cx);
            }))
            .child(header)
            .child(source_row)
            .child(upper_bay)
            .child(bus_matrix)
            .child(fader_well)
            .child(bottom_footer)
    }

    /// Sleek single-row Horizontal Console strip (~62px tall): identity + illuminated mix chips +
    /// 1 horizontal hardware fader & live stereo VU meter + Mute All, Trims popover, Pro tools, FX.
    pub(crate) fn render_horizontal_channel_card(
        &self,
        ch: &ChannelState,
        visible_mixes: &[MixColumnId],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette();
        let pro = self.is_pro();
        let id = ch.id;
        let selected = self.selected_channel == Some(id);
        let has_routes = ch.has_any_routed_mix(visible_mixes);
        let all_muted = ch.all_routed_muted(visible_mixes);
        let master_gain = ch.master_fader_gain_db(visible_mixes);
        let ch_accent = parse_hex_color(&ch.color_accent, p.accent);
        let fader_fill = if !has_routes {
            alpha(p.text_muted, 0.35)
        } else if all_muted {
            alpha(p.danger, 0.55)
        } else {
            ch_accent
        };
        let notch_color = if !has_routes {
            p.text_muted
        } else if all_muted {
            p.danger
        } else {
            ch_accent
        };

        let renaming = self.focused_field == Some(TextFieldId::ChannelRename(id))
            && !matches!(self.popover, Some((PopoverKind::ChannelMenu(_), _)));
        let ch_name = ch.name.clone();
        let drag_name = ch_name.clone();

        let name_slot: gpui::AnyElement = if renaming {
            div()
                .w(px(148.0))
                .child(text_input(
                    eid("hch-rename", ch),
                    TextFieldId::ChannelRename(id),
                    &self.rename_draft,
                    "Channel name",
                    None,
                    true,
                    &p,
                    cx,
                ))
                .into_any_element()
        } else {
            let dbl_name = ch_name.clone();
            div()
                .id(eid("hch-name", ch))
                .truncate()
                .text_size(px(TEXT_BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, ev: &MouseDownEvent, window, cx| {
                        if ev.click_count >= 2 {
                            cx.stop_propagation();
                            window.focus(&view.focus_handle, cx);
                            view.start_channel_rename(id, &dbl_name, cx);
                        }
                    }),
                )
                .child(ch_name)
                .into_any_element()
        };

        let cur_mode = ch.input_mode;
        let source_label = source_display_name(&ch.source, &self.devices);
        let is_app_bound = matches!(ch.source, AudioSource::Application { .. });
        let source_badge = render_source_badge(channel_source_badge(ch, &self.devices), true, &p);
        let hw_mode_badge = (pro && is_hardware_input_channel(ch)).then(|| {
            toggle_pill(
                eid("hch-inmode", ch),
                input_mode_label(cur_mode),
                cur_mode == InputChannelMode::MonoLeft,
                p.accent,
                &p,
            )
            .h(px(18.0))
            .px(px(5.0))
            .flex_none()
            .whitespace_nowrap()
            .on_click(cx.listener(move |view, _, _, cx| {
                view.set_channel_input_mode(id, next_input_mode(cur_mode), cx);
            }))
        });

        let identity_col = div()
            .w(px(222.0))
            .flex_none()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(7.0))
            .cursor_grab()
            .child(
                div()
                    .flex_none()
                    .opacity(0.4)
                    .child(icon(GRIP_VERTICAL, 11.0, p.text_muted)),
            )
            .child(channel_avatar(ch, 36.0, &p))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(name_slot),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(Self::popover_opener(
                                div()
                                    .id(eid("hch-source", ch))
                                    .flex_1()
                                    .min_w(px(56.0))
                                    .h(px(19.0))
                                    .px(px(5.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .rounded(px(5.0))
                                    .bg(p.bg_inset)
                                    .border_1()
                                    .border_color(if is_app_bound {
                                        alpha(p.success, 0.28)
                                    } else {
                                        p.border_subtle
                                    })
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.bg_hover))
                                    .when(is_app_bound, |d| {
                                        d.child(
                                            div()
                                                .size(px(4.5))
                                                .flex_none()
                                                .rounded(px(RADIUS_PILL))
                                                .bg(p.success),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate()
                                            .whitespace_nowrap()
                                            .text_size(px(10.0))
                                            .text_color(p.text_secondary)
                                            .child(source_label),
                                    )
                                    .children(source_badge)
                                    .child(icon(CHEVRON_DOWN, 9.5, p.text_muted)),
                                PopoverKind::ChannelSource(id),
                                cx,
                            ))
                            .children(hw_mode_badge),
                    ),
            );

        // Illuminated mix route pills (compact 2-row 4-per-row matrix for 5+ Potato mixes).
        let route_chips = if visible_mixes.len() >= 5 {
            let chunk_cols = visible_mixes.len().min(4);
            let route_col_w =
                (chunk_cols as f32) * 44.0 + (chunk_cols.saturating_sub(1) as f32) * 3.0;
            let mut col_box = div()
                .flex_none()
                .w(px(route_col_w))
                .flex()
                .flex_col()
                .gap(px(3.0));
            for row_cols in visible_mixes.chunks(4) {
                let mut row = div().flex().items_center().gap(px(3.0));
                for &col in row_cols {
                    row = row.child(
                        self.render_mix_route_chip("hch-rt", ch, col, true, &p, cx)
                            .w(px(44.0)),
                    );
                }
                col_box = col_box.child(row);
            }
            col_box
        } else {
            let chip_cols = visible_mixes.len().clamp(1, 3);
            let route_col_w =
                (chip_cols as f32) * 70.0 + (chip_cols.saturating_sub(1) as f32) * 4.0;
            let mut chips = div()
                .flex_none()
                .w(px(route_col_w))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.0));
            for &col in visible_mixes {
                chips = chips.child(
                    self.render_mix_route_chip("hch-rt", ch, col, false, &p, cx)
                        .w(px(70.0)),
                );
            }
            chips
        };

        // Single horizontal hardware fader + readout + sleek live stereo VU meter below.
        let readout = if !has_routes {
            "—".to_owned()
        } else if pro {
            format_db(master_gain)
        } else {
            format_percent(master_gain)
        };

        let live_h_meter = self.meter_cache.live_meter(
            MeterKey::ChannelHorizontal(id),
            MeterSource::Channel(id),
            false,
            cx,
        );

        let fader_col = div()
            .flex_1()
            .min_w(px(176.0))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w(px(110.0)).child(console_fader(
                        eid("hch-master-fdr", ch),
                        false,
                        gain_db_to_ratio(master_gain),
                        gain_db_to_ratio(0.0),
                        fader_fill,
                        notch_color,
                        &p,
                        cx,
                        move |view, input, cx| view.channel_master_slider_input(id, input, cx),
                    )))
                    .child(
                        div()
                            .id(eid("hch-master-val", ch))
                            .w(px(50.0))
                            .flex_none()
                            .whitespace_nowrap()
                            .text_right()
                            .text_size(px(TEXT_CAPTION))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if !has_routes || all_muted {
                                p.text_muted
                            } else {
                                p.text_primary
                            })
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.select_channel(id, cx);
                                view.reset_channel_volumes(id, cx);
                            }))
                            .child(readout),
                    ),
            )
            .child(live_h_meter);

        // Right controls: Mute All, Per-Mix Trims, optional VM aux, optional Pro pills, FX, Menu.
        let mute_all_btn = div()
            .id(eid("hch-mute-all", ch))
            .flex_none()
            .size(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_CONTROL))
            .bg(if all_muted {
                p.muted_surface
            } else {
                p.bg_elevated
            })
            .border_1()
            .border_color(if all_muted {
                p.muted_border
            } else {
                p.border_subtle
            })
            .when(!has_routes, |d| d.opacity(0.45))
            .cursor_pointer()
            .hover(|s| {
                s.bg(if all_muted {
                    alpha(p.danger, 0.24)
                } else {
                    p.bg_hover
                })
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| {
                if view.channel(id).is_some_and(|c| {
                    c.has_any_routed_mix(&view.state.ordered_visible_mix_columns())
                }) {
                    view.toggle_channel_mute_all(id, cx);
                }
            }))
            .child(icon(
                if all_muted { VOLUME_MUTED } else { VOLUME },
                14.5,
                if all_muted {
                    p.danger
                } else {
                    p.text_secondary
                },
            ));

        let fx_on = fx_active(ch);
        let plug_count = ch.plugins.iter().filter(|pl| pl.enabled).count();
        let fx_label = if plug_count > 0 {
            format!("FX · {plug_count}")
        } else {
            "FX".to_owned()
        };

        let controls_col = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(mute_all_btn)
            .child(self.render_trims_trigger(eid("hch-trims", ch), ch, visible_mixes, 28.0, &p, cx))
            .when(pro, |d| {
                d.child(
                    self.meter_cache
                        .live_peak_badge(id, PeakBadgeVariant::HorizontalCard, cx),
                )
                .child(
                    toggle_pill(eid("hch-phase", ch), "Ø", ch.phase_invert, p.danger, &p)
                        .px(px(6.0))
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.toggle_channel_phase(id, cx)),
                        ),
                )
                .child(
                    toggle_pill(eid("hch-mono", ch), "Mono", ch.mono, p.accent, &p).on_click(
                        cx.listener(move |view, _, _, cx| view.toggle_channel_mono(id, cx)),
                    ),
                )
                .child(
                    toggle_pill(eid("hch-solo", ch), "Solo", ch.solo, p.warn, &p).on_click(
                        cx.listener(move |view, _, _, cx| view.toggle_channel_solo(id, cx)),
                    ),
                )
                .child(
                    icon_button(
                        eid("hch-link", ch),
                        if ch.linked_faders { LINK } else { UNLINK },
                        if ch.linked_faders {
                            p.accent
                        } else {
                            p.text_muted
                        },
                        &p,
                    )
                    .size(px(26.0))
                    .on_click(cx.listener(move |view, _, _, cx| view.toggle_channel_link(id, cx))),
                )
            })
            .child(Self::popover_opener(
                div()
                    .id(eid("hch-fx", ch))
                    .min_w(px(64.0))
                    .flex_none()
                    .h(px(28.0))
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .whitespace_nowrap()
                    .rounded(px(RADIUS_PILL))
                    .bg(if fx_on {
                        alpha(p.accent, 0.14)
                    } else {
                        p.bg_elevated
                    })
                    .border_1()
                    .border_color(if fx_on {
                        alpha(p.accent, 0.40)
                    } else {
                        p.border_subtle
                    })
                    .text_size(px(TEXT_CAPTION))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if fx_on { p.accent } else { p.text_primary })
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .child(icon(
                        SPARKLES,
                        14.0,
                        if fx_on { p.accent } else { p.text_secondary },
                    ))
                    .child(fx_label)
                    .when(fx_on, |d| {
                        d.child(div().size(px(5.0)).rounded(px(RADIUS_PILL)).bg(p.accent))
                    }),
                PopoverKind::ChannelEffects(id),
                cx,
            ))
            .child(Self::popover_opener(
                icon_button_raw(eid("hch-more", ch), MORE, p.text_secondary, &p).size(px(26.0)),
                PopoverKind::ChannelMenu(id),
                cx,
            ));

        let drag_palette = p;
        let accent = p.accent;
        let hover_bg = p.bg_hover;

        div()
            .id(eid("hch-card", ch))
            .flex_none()
            .w_full()
            .px(px(12.0))
            .py(px(9.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if selected {
                p.accent
            } else if all_muted {
                p.muted_border
            } else {
                p.border_default
            })
            .flex()
            .items_center()
            .gap(px(12.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _, cx| view.select_channel(id, cx)),
            )
            .on_drag(
                DragChannel {
                    id,
                    name: drag_name,
                },
                move |drag, _, _, cx| drag_badge_view(drag.name.clone(), &drag_palette, cx),
            )
            .drag_over::<DragChannel>(move |style, dragged, _, _| {
                if dragged.id != id {
                    style.border_2().border_color(accent).bg(hover_bg)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |view, dragged: &DragChannel, _, cx| {
                view.reorder_channel_to(dragged.id, id, cx);
            }))
            .child(identity_col)
            .child(route_chips)
            .child(fader_col)
            .child(controls_col)
    }

    fn render_strip_footer(
        &self,
        ch: &ChannelState,
        pro: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let fx_on = fx_active(ch);
        let plug_count = ch.plugins.iter().filter(|pl| pl.enabled).count();
        let fx_label = if plug_count > 0 {
            format!("FX · {plug_count}")
        } else {
            "FX".to_owned()
        };

        div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .when(pro, |d| {
                d.child(
                    icon_button(
                        eid("ch-link", ch),
                        if ch.linked_faders { LINK } else { UNLINK },
                        if ch.linked_faders {
                            p.accent
                        } else {
                            p.text_muted
                        },
                        p,
                    )
                    .size(px(26.0))
                    .on_click(cx.listener(move |view, _, _, cx| view.toggle_channel_link(id, cx))),
                )
            })
            .child(Self::popover_opener(
                div()
                    .id(eid("ch-fx", ch))
                    .flex_1()
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .rounded(px(RADIUS_PILL))
                    .bg(if fx_on {
                        alpha(p.accent, 0.14)
                    } else {
                        p.bg_elevated
                    })
                    .border_1()
                    .border_color(if fx_on {
                        alpha(p.accent, 0.4)
                    } else {
                        p.border_subtle
                    })
                    .text_size(px(TEXT_CAPTION))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if fx_on { p.accent } else { p.text_primary })
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .child(icon(
                        SPARKLES,
                        14.0,
                        if fx_on { p.accent } else { p.text_secondary },
                    ))
                    .child(fx_label)
                    .when(fx_on, |d| {
                        d.child(div().size(px(5.0)).rounded(px(RADIUS_PILL)).bg(p.accent))
                    }),
                PopoverKind::ChannelEffects(id),
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{BananaBus, ChannelConfig, MixerState};
    use uuid::Uuid;

    #[test]
    fn potato_bus_rows_split_hardware_and_virtual_for_five_plus_mixes() {
        let a2 = Uuid::new_v4();
        let a3 = Uuid::new_v4();
        let a4 = Uuid::new_v4();
        let a5 = Uuid::new_v4();
        let b2 = Uuid::new_v4();
        let b3 = Uuid::new_v4();
        let custom_mixes = vec![
            CustomMixState {
                id: a2,
                name: "A2".into(),
                kind: MixKind::Hardware,
                output_device_id: None,
                gain_db: 0.0,
                muted: false,
                color_accent: "#38BDF8".into(),
            },
            CustomMixState {
                id: a3,
                name: "A3".into(),
                kind: MixKind::Hardware,
                output_device_id: None,
                gain_db: 0.0,
                muted: false,
                color_accent: "#A855F7".into(),
            },
            CustomMixState {
                id: a4,
                name: "A4".into(),
                kind: MixKind::Hardware,
                output_device_id: None,
                gain_db: 0.0,
                muted: false,
                color_accent: "#F97316".into(),
            },
            CustomMixState {
                id: a5,
                name: "A5".into(),
                kind: MixKind::Hardware,
                output_device_id: None,
                gain_db: 0.0,
                muted: false,
                color_accent: "#8B5CF6".into(),
            },
            CustomMixState {
                id: b2,
                name: "B2".into(),
                kind: MixKind::Virtual,
                output_device_id: None,
                gain_db: 0.0,
                muted: false,
                color_accent: "#14B8A6".into(),
            },
            CustomMixState {
                id: b3,
                name: "B3".into(),
                kind: MixKind::Virtual,
                output_device_id: None,
                gain_db: 0.0,
                muted: false,
                color_accent: "#10B981".into(),
            },
        ];

        // Standard <= 4 mixes stay 2-per-row.
        let standard = vec![
            MixColumnId::Monitor,
            MixColumnId::Stream,
            MixColumnId::Custom { id: a2 },
            MixColumnId::Custom { id: b2 },
        ];
        assert_eq!(
            potato_bus_rows(&standard, &custom_mixes),
            vec![
                vec![MixColumnId::Monitor, MixColumnId::Stream],
                vec![
                    MixColumnId::Custom { id: a2 },
                    MixColumnId::Custom { id: b2 }
                ],
            ]
        );

        // 8 Potato mixes partition cleanly into A1-A5 (Hardware) and B1-B3 (Virtual).
        let potato = vec![
            MixColumnId::Monitor,
            MixColumnId::Custom { id: a2 },
            MixColumnId::Custom { id: a3 },
            MixColumnId::Custom { id: a4 },
            MixColumnId::Custom { id: a5 },
            MixColumnId::Stream,
            MixColumnId::Custom { id: b2 },
            MixColumnId::Custom { id: b3 },
        ];
        assert_eq!(
            potato_bus_rows(&potato, &custom_mixes),
            vec![
                vec![
                    MixColumnId::Monitor,
                    MixColumnId::Custom { id: a2 },
                    MixColumnId::Custom { id: a3 },
                    MixColumnId::Custom { id: a4 },
                    MixColumnId::Custom { id: a5 },
                ],
                vec![
                    MixColumnId::Stream,
                    MixColumnId::Custom { id: b2 },
                    MixColumnId::Custom { id: b3 },
                ],
            ]
        );

        // All same-kind mixes fallback to 4-per-row chunking.
        let all_hw = vec![
            MixColumnId::Monitor,
            MixColumnId::Custom { id: a2 },
            MixColumnId::Custom { id: a3 },
            MixColumnId::Custom { id: a4 },
            MixColumnId::Custom { id: a5 },
        ];
        assert_eq!(
            potato_bus_rows(&all_hw, &custom_mixes),
            vec![
                vec![
                    MixColumnId::Monitor,
                    MixColumnId::Custom { id: a2 },
                    MixColumnId::Custom { id: a3 },
                    MixColumnId::Custom { id: a4 },
                ],
                vec![MixColumnId::Custom { id: a5 }],
            ]
        );
    }

    #[test]
    fn compact_bus_labels_stay_short_and_legible() {
        let mut state = MixerState::empty();
        let iem_id = Uuid::new_v4();
        let a2_id = Uuid::new_v4();
        let long_id = Uuid::new_v4();
        let custom = vec![
            CustomMixState {
                id: iem_id,
                name: "IEM Audio".into(),
                kind: MixKind::Hardware,
                output_device_id: None,
                gain_db: 0.0,
                muted: false,
                color_accent: "#38BDF8".into(),
            },
            CustomMixState {
                id: a2_id,
                name: "A2 · Speakers".into(),
                kind: MixKind::Hardware,
                output_device_id: None,
                gain_db: 0.0,
                muted: false,
                color_accent: "#A855F7".into(),
            },
            CustomMixState {
                id: long_id,
                name: "Headphones".into(),
                kind: MixKind::Hardware,
                output_device_id: None,
                gain_db: 0.0,
                muted: false,
                color_accent: "#F97316".into(),
            },
        ];

        assert_eq!(
            compact_bus_label_for(&state.master, &custom, MixColumnId::Monitor),
            "My"
        );
        assert_eq!(
            compact_bus_label_for(&state.master, &custom, MixColumnId::Stream),
            "Str"
        );
        assert_eq!(
            compact_bus_label_for(&state.master, &custom, MixColumnId::Custom { id: iem_id }),
            "IEM"
        );
        assert_eq!(
            compact_bus_label_for(&state.master, &custom, MixColumnId::Custom { id: a2_id }),
            "A2"
        );
        assert_eq!(
            compact_bus_label_for(&state.master, &custom, MixColumnId::Custom { id: long_id }),
            "Head"
        );

        state.master.voicemeeter_mode = true;
        assert_eq!(
            compact_bus_label_for(&state.master, &custom, MixColumnId::Monitor),
            "A1"
        );
        assert_eq!(
            compact_bus_label_for(&state.master, &custom, MixColumnId::Stream),
            "B1"
        );
    }

    #[test]
    fn channel_source_badge_distinguishes_isolated_echo_safe_hardware_and_vaio() {
        let devices = vec![
            AudioDeviceInfo {
                id: "vaio-1".into(),
                name: "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "cable-1".into(),
                name: "CABLE Input (VB-Audio Virtual Cable)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "spk-1".into(),
                name: "Speakers (Realtek)".into(),
                direction: AudioDirection::Output,
                is_default: true,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
        ];

        let make_ch = |source: AudioSource| {
            ChannelState::from_config(
                ChannelConfig {
                    name: "Test".into(),
                    kind: ChannelKind::Custom,
                    input_device_id: None,
                    color_accent: None,
                    source: Some(source),
                },
                0,
            )
        };

        let iso = make_ch(AudioSource::Application {
            process_name: "discord.exe".into(),
            pid: None,
            isolated_device_id: Some("cable-1".into()),
            isolated_device_name: Some("CABLE Input".into()),
        });
        assert_eq!(
            channel_source_badge(&iso, &devices),
            ChannelSourceBadge::IsolatedApp
        );

        let mut uniso = make_ch(AudioSource::Application {
            process_name: "spotify.exe".into(),
            pid: None,
            isolated_device_id: None,
            isolated_device_name: None,
        });
        assert_eq!(
            channel_source_badge(&uniso, &devices),
            ChannelSourceBadge::None
        );
        uniso.set_route(BananaBus::A1, false);
        assert_eq!(
            channel_source_badge(&uniso, &devices),
            ChannelSourceBadge::EchoSafeApp
        );

        let mic = make_ch(AudioSource::DefaultInput);
        assert_eq!(
            channel_source_badge(&mic, &devices),
            ChannelSourceBadge::HardwareInput
        );

        let vaio = make_ch(AudioSource::LoopbackDevice {
            device_id: "vaio-1".into(),
        });
        assert_eq!(
            channel_source_badge(&vaio, &devices),
            ChannelSourceBadge::VirtualLoopback { is_vaio: true }
        );

        let virt = make_ch(AudioSource::LoopbackDevice {
            device_id: "cable-1".into(),
        });
        assert_eq!(
            channel_source_badge(&virt, &devices),
            ChannelSourceBadge::VirtualLoopback { is_vaio: false }
        );

        let phys = make_ch(AudioSource::LoopbackDevice {
            device_id: "spk-1".into(),
        });
        assert_eq!(
            channel_source_badge(&phys, &devices),
            ChannelSourceBadge::None
        );
    }

    #[test]
    fn potato_source_placeholder_distinguishes_hardware_and_virtual_strips() {
        assert_eq!(potato_source_placeholder(true), "+ Select Input");
        assert_eq!(potato_source_placeholder(false), "+ Assign App / Sink");
    }

    #[test]
    fn sessions_for_channel_routes_loopback_default_system_and_apps_without_duplication() {
        let make_dev = |id: &str, dir: AudioDirection, is_default: bool| AudioDeviceInfo {
            id: id.into(),
            name: id.into(),
            direction: dir,
            is_default,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        };
        let make_ch = |name: &str, source: AudioSource, hidden: bool| {
            let mut ch = ChannelState::from_config(
                ChannelConfig {
                    name: name.into(),
                    kind: ChannelKind::Custom,
                    input_device_id: None,
                    color_accent: None,
                    source: Some(source),
                },
                0,
            );
            ch.hidden = hidden;
            ch
        };
        let make_sess = |endpoint_id: &str, pid: u32, proc_name: &str| EndpointAppSession {
            endpoint_id: endpoint_id.into(),
            pid,
            process_name: proc_name.into(),
            display_name: proc_name.trim_end_matches(".exe").into(),
            volume: 0.75,
            muted: false,
            active: true,
        };

        let devices = vec![
            make_dev("spk-default", AudioDirection::Output, true),
            make_dev("vaio-aux", AudioDirection::Output, false),
            make_dev("cable-discord", AudioDirection::Output, false),
            make_dev("mic-1", AudioDirection::Input, true),
        ];

        let ch_sys = make_ch("VAIO · System", AudioSource::DefaultSystemLoopback, false);
        let ch_aux = make_ch(
            "VAIO Aux",
            AudioSource::LoopbackDevice {
                device_id: "vaio-aux".into(),
            },
            false,
        );
        let ch_discord = make_ch(
            "Discord",
            AudioSource::Application {
                process_name: "discord.exe".into(),
                pid: Some(10),
                isolated_device_id: Some("cable-discord".into()),
                isolated_device_name: Some("CABLE".into()),
            },
            false,
        );
        let ch_spotify_iso_missing = make_ch(
            "Spotify",
            AudioSource::Application {
                process_name: "Spotify.exe".into(),
                pid: Some(20),
                isolated_device_id: Some("offline-sink".into()),
                isolated_device_name: Some("Offline".into()),
            },
            false,
        );
        let ch_hidden_chrome = make_ch(
            "Hidden Browser",
            AudioSource::Application {
                process_name: "chrome.exe".into(),
                pid: Some(30),
                isolated_device_id: None,
                isolated_device_name: None,
            },
            true,
        );
        let ch_mic = make_ch("Mic 1", AudioSource::DefaultInput, false);
        let ch_none = make_ch("Unassigned", AudioSource::None, false);
        let all_channels = vec![
            ch_sys.clone(),
            ch_aux.clone(),
            ch_discord.clone(),
            ch_spotify_iso_missing.clone(),
            ch_hidden_chrome,
            ch_mic.clone(),
            ch_none.clone(),
        ];

        let sessions = vec![
            make_sess("spk-default", 11, "Discord.exe"),
            make_sess("spk-default", 21, "spotify.exe"),
            make_sess("spk-default", 31, "chrome.exe"),
            make_sess("spk-default", 41, "valorant.exe"),
            make_sess("vaio-aux", 51, "obs64.exe"),
            make_sess("cable-discord", 12, "Discord.exe"),
        ];

        // LoopbackDevice returns only sessions on that endpoint.
        let aux_hits: Vec<&str> = sessions_for_channel(&ch_aux, &all_channels, &devices, &sessions)
            .into_iter()
            .map(|s| s.process_name.as_str())
            .collect();
        assert_eq!(aux_hits, vec!["obs64.exe"]);

        // DefaultSystemLoopback returns default output sessions excluding visible Application channels
        // (`Discord.exe` and `Spotify.exe`), while keeping unclaimed apps and apps only on hidden strips.
        let sys_hits: Vec<&str> = sessions_for_channel(&ch_sys, &all_channels, &devices, &sessions)
            .into_iter()
            .map(|s| s.process_name.as_str())
            .collect();
        assert_eq!(sys_hits, vec!["chrome.exe", "valorant.exe"]);

        // Missing default output device fails cleanly to empty.
        let no_default = vec![make_dev("vaio-aux", AudioDirection::Output, false)];
        assert!(sessions_for_channel(&ch_sys, &all_channels, &no_default, &sessions).is_empty());

        // Application prefers isolated_device_id when it has a matching session...
        let discord_hits: Vec<&str> =
            sessions_for_channel(&ch_discord, &all_channels, &devices, &sessions)
                .into_iter()
                .map(|s| s.endpoint_id.as_str())
                .collect();
        assert_eq!(discord_hits, vec!["cable-discord"]);

        // ...and falls back to any endpoint where that app is playing if isolated endpoint has none.
        let spotify_hits: Vec<&str> =
            sessions_for_channel(&ch_spotify_iso_missing, &all_channels, &devices, &sessions)
                .into_iter()
                .map(|s| s.endpoint_id.as_str())
                .collect();
        assert_eq!(spotify_hits, vec!["spk-default"]);

        // Hardware inputs and unassigned channels never show app sessions.
        assert!(sessions_for_channel(&ch_mic, &all_channels, &devices, &sessions).is_empty());
        assert!(sessions_for_channel(&ch_none, &all_channels, &devices, &sessions).is_empty());
    }

    #[test]
    fn potato_strip_bands_stay_locked_and_consistent_across_apps_modes() {
        let inline_h = potato_upper_bay_height(PotatoAppsDisplay::InlineBay);
        let compact_h = potato_upper_bay_height(PotatoAppsDisplay::CompactPill);
        assert_eq!(inline_h, POTATO_UPPER_BAY_INLINE_H);
        assert_eq!(compact_h, POTATO_UPPER_BAY_COMPACT_H);
        assert!(inline_h > compact_h);
        // Bus buttons & footer keys are enlarged past 24px for comfortable clicking.
        const {
            assert!(POTATO_BUS_ROW_H >= 24.0);
            assert!(POTATO_FOOTER_H >= 28.0);
        }
        assert_eq!(
            POTATO_BUS_BAND_H,
            POTATO_BUS_ROW_H * 2.0 + POTATO_BUS_ROW_GAP
        );
    }

    #[test]
    fn potato_strip_display_name_stays_distinct_when_compact_and_full_when_wide() {
        assert_eq!(potato_strip_display_name("Mic 1", true), "Mic 1");
        assert_eq!(potato_strip_display_name("HW Input 2", true), "Input 2");
        assert_eq!(potato_strip_display_name("HW Input 3", true), "Input 3");
        assert_eq!(potato_strip_display_name("VAIO · System", true), "System");
        assert_eq!(potato_strip_display_name("VAIO Aux · Voice", true), "Voice");
        assert_eq!(potato_strip_display_name("VAIO 3 · Music", true), "Music");
        // Custom user labels are left untouched even in compact strips.
        assert_eq!(potato_strip_display_name("Discord", true), "Discord");
        // Wide strips always display full titles verbatim.
        assert_eq!(potato_strip_display_name("HW Input 2", false), "HW Input 2");
        assert_eq!(
            potato_strip_display_name("VAIO Aux · Voice", false),
            "VAIO Aux · Voice"
        );
    }
}
