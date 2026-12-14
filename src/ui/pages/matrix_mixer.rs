//! Wave Link 3.0-grade borderless routing matrix: channels down column 0, mixes across
//! (My Mix, Stream Mix, Custom Mixes). Every cell is a flat tile: routed (mute + send capsule),
//! muted (deep-red tile), or unrouted (calm empty tile, click to route). No master dock here.

use std::cell::Cell;
use std::rc::Rc;

use gpui::assets::IconName;
use gpui::{
    canvas, div, prelude::*, px, Bounds, Context, Div, ElementId, FontWeight, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, ScrollEvent, Stateful, Window,
};

use crate::audio::app_routing::classify_virtual_sink_name;
use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, AuditionTarget, BananaBus, ChannelState, CustomMixState,
    DualOutputMode, MasterBusState, MixColumnId, MixId,
};
use crate::system::settings::MixerLayout;
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{
    drag_badge_view, icon_button, segmented_compact, text_input, DragChannel, DragMixColumn,
    TextFieldId, ViewAction,
};
use crate::ui::components::live_meters::{CapsuleKey, MeterSource, PeakBadgeVariant};
use crate::ui::design::icons::{
    icon, BROADCAST, CHEVRON_DOWN, CHEVRON_LEFT, CHEVRON_RIGHT, GRIP_VERTICAL, HEADPHONES,
    IEM_EARPHONE, MORE, PLUS, RECORD_DOT, SLIDERS, STOP_SQUARE, VOLUME, VOLUME_MUTED, WAVEFORM,
    WIN_CLOSE,
};
use crate::ui::design::theme::{alpha, parse_hex_color, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_PILL};
use crate::ui::design::typography::{tabular_nums, MONO_FONT_FAMILY};
use crate::ui::model::{device_display_name, format_db, format_duration_ms, gain_db_to_ratio};
use crate::ui::overlays::popovers::{MatrixMixTarget, PopoverKind};
use crate::ui::pages::channel_card::fx_active;
use crate::ui::state::{clamp_scroll_y, set_scroll_x, shift_scroll_x, MixerView};

const COL0_W: f32 = 340.0;
const MIN_MIX_W: f32 = 220.0;
const PLUS_W: f32 = 52.0;
const OUTER_PAD_X: f32 = 56.0;
const HEADER_H: f32 = 84.0;
const ROW_H: f32 = 68.0;
const GAP: f32 = 10.0;

/// Responsive mix column width computed from the viewport and effective sidebar widths so rows
/// align edge-to-edge when maximized and fall back to horizontal scroll at `MIN_MIX_W`.
pub(crate) fn matrix_mix_col_width(
    viewport_width_px: f32,
    sidebar_width_px: f32,
    mix_count: usize,
) -> f32 {
    if !viewport_width_px.is_finite() || !sidebar_width_px.is_finite() {
        return MIN_MIX_W;
    }
    let count = mix_count.max(1);
    let avail_w = (viewport_width_px - sidebar_width_px - OUTER_PAD_X).max(0.0);
    let gaps = (count + 1) as f32 * GAP;
    (((avail_w - COL0_W - PLUS_W - gaps) / count as f32).floor()).max(MIN_MIX_W)
}

/// Computes `(thumb_left_px, thumb_width_px)` for a horizontal scrollbar track.
pub(crate) fn horizontal_scrollbar_thumb(
    track_w: f32,
    viewport_w: f32,
    content_w: f32,
    offset_x: f32,
) -> (f32, f32) {
    if !track_w.is_finite()
        || !viewport_w.is_finite()
        || !content_w.is_finite()
        || track_w <= 0.0
        || content_w <= viewport_w + 0.5
    {
        return (0.0, track_w.max(0.0));
    }
    let min_thumb = 36.0f32.min(track_w);
    let thumb_w = ((viewport_w / content_w) * track_w).clamp(min_thumb, track_w);
    let max_offset = (content_w - viewport_w).max(1.0);
    let progress = (-offset_x / max_offset).clamp(0.0, 1.0);
    let travel = (track_w - thumb_w).max(0.0);
    (progress * travel, thumb_w)
}

/// Clamps the pinned mix-header horizontal offset cleanly to `[-effective_max_x.max(0.0), 0.0]`,
/// returning `0.0` for non-finite values or when `effective_max_x <= 0.5`.
pub(crate) fn pinned_header_offset_x(offset_x: f32, effective_max_x: f32) -> f32 {
    if !offset_x.is_finite() || !effective_max_x.is_finite() || effective_max_x <= 0.5 {
        return 0.0;
    }
    offset_x.clamp(-effective_max_x.max(0.0), 0.0)
}

/// Visual state of one channel x mix routing cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MatrixCell {
    Active,
    Muted,
    Unrouted,
}

impl MatrixCell {
    pub(crate) const fn resolve(routed: bool, muted: bool) -> Self {
        match (routed, muted) {
            (false, _) => Self::Unrouted,
            (true, true) => Self::Muted,
            (true, false) => Self::Active,
        }
    }
}

/// One mix column of the matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MixColumn {
    My,
    Stream,
    Custom(MixId),
}

impl MixColumn {
    fn tag(self) -> String {
        match self {
            Self::My => "my".to_owned(),
            Self::Stream => "st".to_owned(),
            Self::Custom(id) => id.to_string(),
        }
    }

    const fn target(self) -> MatrixMixTarget {
        match self {
            Self::My => MatrixMixTarget::Monitor,
            Self::Stream => MatrixMixTarget::Stream,
            Self::Custom(id) => MatrixMixTarget::Custom(id),
        }
    }
}

impl From<MixColumnId> for MixColumn {
    fn from(col: MixColumnId) -> Self {
        match col {
            MixColumnId::Monitor => Self::My,
            MixColumnId::Stream => Self::Stream,
            MixColumnId::Custom { id } => Self::Custom(id),
        }
    }
}

/// `(cell, send gain dB)` of `ch` in `col`; a custom mix without a stored send is unrouted.
pub(crate) fn channel_cell(ch: &ChannelState, col: MixColumn) -> (MatrixCell, f32) {
    let (routed, muted, gain) = match col {
        MixColumn::My => (ch.route_to_monitor, ch.monitor_muted, ch.monitor_gain_db),
        MixColumn::Stream => (ch.route_to_stream, ch.stream_muted, ch.stream_gain_db),
        MixColumn::Custom(id) => ch
            .custom_sends
            .iter()
            .find(|s| s.mix_id == id)
            .map_or((false, false, 0.0), |s| (s.routed, s.muted, s.gain_db)),
    };
    (MatrixCell::resolve(routed, muted), gain)
}

fn eid(prefix: &str, ch: &ChannelState, col: MixColumn) -> ElementId {
    ElementId::Name(format!("{prefix}-{}-{}", ch.id.0, col.tag()).into())
}

/// Flat borderless tile: `bg_surface`, 10px radius, no stroke.
fn tile(id: impl Into<ElementId>, p: &Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .rounded(px(RADIUS_CARD))
        .bg(p.bg_surface)
}

/// 36px top-bar pill (`bg_surface` with subtle border). Callers using `.on_click` attach their own
/// `on_mouse_down(stop_propagation)`; `Self::popover_opener` callers leave mouse-down single-bound.
fn bar_pill(id: &'static str, p: &Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(36.0))
        .px(px(14.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .rounded(px(RADIUS_PILL))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .text_size(px(13.0))
        .cursor_pointer()
        .hover(|s| s.bg(p.bg_hover).border_color(p.border_default))
}

/// 18px glyph button with a 28px hit target (no pre-attached `on_mouse_down` so
/// `Self::popover_opener` never double-binds).
fn glyph_btn(
    id: impl Into<ElementId>,
    glyph: IconName,
    tint: gpui::Hsla,
    p: &Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .cursor_pointer()
        .hover(|s| s.bg(p.bg_hover))
        .child(icon(glyph, 18.0, tint))
}

fn audition_target_label(
    master: &MasterBusState,
    custom_mixes: &[CustomMixState],
    target: AuditionTarget,
) -> String {
    match target {
        AuditionTarget::Monitor => master.monitor_display_name().to_owned(),
        AuditionTarget::Stream => master.stream_display_name().to_owned(),
        AuditionTarget::Both => "Both Mixes".to_owned(),
        AuditionTarget::Custom { id } => custom_mixes
            .iter()
            .find(|m| m.id == id)
            .map_or_else(|| "Custom Mix".to_owned(), |m| m.name.clone()),
    }
}

/// Trims redundant Windows role prefixes (`Speakers (2- SG-286)` -> `2- SG-286`) when joining
/// two device names in the top-bar `on ...` pill so both hardware names stay visible.
fn compact_endpoint_label(name: &str) -> &str {
    const PREFIXES: &[&str] = &[
        "Speakers (",
        "Headphones (",
        "Headset Earphone (",
        "Line (",
        "Digital Audio (",
    ];
    for prefix in PREFIXES {
        if let Some(inner) = name.strip_prefix(prefix).and_then(|s| s.strip_suffix(')')) {
            let trimmed = inner.trim();
            if !trimmed.is_empty() {
                return trimmed;
            }
        }
    }
    name
}

fn is_physical_output_device(device_id: &str, outputs: &[AudioDeviceInfo]) -> bool {
    match outputs.iter().find(|d| d.id == device_id) {
        Some(dev) => !dev.is_elgato_virtual && classify_virtual_sink_name(&dev.name).is_none(),
        None => false,
    }
}

fn audition_target_device_display(
    master: &MasterBusState,
    custom_mixes: &[CustomMixState],
    outputs: &[AudioDeviceInfo],
    target: AuditionTarget,
) -> (String, PopoverKind) {
    match target {
        AuditionTarget::Monitor => (
            device_display_name(
                master.bus(BananaBus::A1).output_device_id.as_deref(),
                outputs,
                "System default",
            ),
            PopoverKind::OutputDevice(BananaBus::A1),
        ),
        AuditionTarget::Stream => (
            device_display_name(
                master.bus(BananaBus::B1).output_device_id.as_deref(),
                outputs,
                "System default",
            ),
            PopoverKind::OutputDevice(BananaBus::B1),
        ),
        AuditionTarget::Custom { id } => (
            device_display_name(
                custom_mixes
                    .iter()
                    .find(|m| m.id == id)
                    .and_then(|m| m.output_device_id.as_deref()),
                outputs,
                "System default",
            ),
            PopoverKind::CustomMixOutputDevice(id),
        ),
        AuditionTarget::Both => {
            let a1_id = master
                .bus(BananaBus::A1)
                .output_device_id
                .as_deref()
                .filter(|s| !s.is_empty());
            let a1_resolved_id =
                a1_id.or_else(|| outputs.iter().find(|d| d.is_default).map(|d| d.id.as_str()));
            let a1_name = device_display_name(a1_resolved_id, outputs, "System default");
            let b1_id = master
                .bus(BananaBus::B1)
                .output_device_id
                .as_deref()
                .filter(|s| !s.is_empty());
            if let Some(b1) = b1_id {
                if a1_resolved_id != Some(b1) && is_physical_output_device(b1, outputs) {
                    let b1_name = device_display_name(Some(b1), outputs, "System default");
                    let label = format!(
                        "{} + {}",
                        compact_endpoint_label(&a1_name),
                        compact_endpoint_label(&b1_name)
                    );
                    return (label, PopoverKind::OutputDevice(BananaBus::A1));
                }
            }
            (a1_name, PopoverKind::OutputDevice(BananaBus::A1))
        }
    }
}

impl MixerView {
    pub(crate) fn render_matrix_page(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let visible: Vec<&ChannelState> =
            self.state.channels.iter().filter(|c| !c.hidden).collect();

        let visible_mix_ids = self.state.ordered_visible_mix_columns();
        let columns: Vec<MixColumn> = visible_mix_ids
            .iter()
            .copied()
            .map(MixColumn::from)
            .collect();
        let outputs = self.devices_in(AudioDirection::Output);

        let viewport_w = f32::from(window.viewport_size().width);
        let sidebar_w = self.sidebar_width(window);
        let mix_col_w = matrix_mix_col_width(viewport_w, sidebar_w, columns.len());
        let avail_mixes_w = (viewport_w - sidebar_w - OUTER_PAD_X - COL0_W - GAP).max(0.0);
        let total_mixes_w = columns.len() as f32 * mix_col_w + PLUS_W + columns.len() as f32 * GAP;
        let expected_max_x = (total_mixes_w - avail_mixes_w).max(0.0);
        let measured_max_x = f32::from(self.matrix_mix_scroll.max_offset().x).max(0.0);
        let effective_max_x = if measured_max_x > 0.5 {
            measured_max_x
        } else {
            expected_max_x
        };
        let mixes_overflow = effective_max_x > 1.0;
        let page_has_v_overflow = f32::from(self.matrix_page_scroll.max_offset().y) > 1.0;
        if f32::from(self.matrix_mix_scroll.offset().x) < -effective_max_x - 0.5 {
            set_scroll_x(
                &self.matrix_mix_scroll,
                f32::from(self.matrix_mix_scroll.offset().x),
                expected_max_x,
            );
        }
        let header_offset_x = pinned_header_offset_x(
            f32::from(self.matrix_mix_scroll.offset().x),
            effective_max_x,
        );

        let pinned_header_bar = (!visible.is_empty()).then(|| {
            let mut header_row = div()
                .flex_none()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(GAP))
                .ml(px(header_offset_x));
            for &col in &columns {
                header_row = header_row.child(
                    self.render_mix_header(col, &outputs, &p, cx)
                        .w(px(mix_col_w)),
                );
            }
            let add_mix_tile = tile("mx-add-mix", &p)
                .w(px(PLUS_W))
                .h(px(HEADER_H))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover))
                .child(icon(PLUS, 20.0, p.text_secondary));
            header_row =
                header_row.child(Self::popover_opener(add_mix_tile, PopoverKind::AddMix, cx));

            let mix_scroll_for_header = self.matrix_mix_scroll.clone();
            let header_viewport = div()
                .id("mx-header-viewport")
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_row()
                .overflow_hidden()
                .on_scroll(cx.listener(move |_, ev: &ScrollEvent, window, cx| {
                    let max_x = f32::from(mix_scroll_for_header.max_offset().x).max(0.0);
                    if max_x <= 0.5 {
                        return;
                    }
                    let delta = ev.delta.pixel_delta(window.line_height());
                    let dx = f32::from(delta.x);
                    let dy = f32::from(delta.y);
                    let shift = if dx.abs() > 0.01 {
                        dx
                    } else if !ev.modifiers.shift && dy.abs() > 0.01 {
                        dy
                    } else {
                        0.0
                    };
                    if shift.abs() > 0.01 {
                        shift_scroll_x(&mix_scroll_for_header, shift);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(header_row);

            div()
                .flex_none()
                .w_full()
                .px(px(28.0))
                .pt(px(14.0))
                .pb(px(GAP))
                .flex()
                .items_start()
                .gap(px(GAP))
                .child(div().flex_none().w(px(COL0_W)).h(px(HEADER_H)))
                .child(header_viewport)
        });

        let grid = if visible.is_empty() {
            self.render_empty_deck(cx).into_any_element()
        } else {
            let mut col0 = div()
                .flex_none()
                .w(px(COL0_W))
                .flex()
                .flex_col()
                .gap(px(GAP));
            for ch in &visible {
                col0 = col0.child(self.render_matrix_channel(ch, &visible_mix_ids, &p, cx));
            }
            col0 = col0.child(Self::popover_opener(
                tile("mx-create-channel", &p)
                    .w_full()
                    .h(px(56.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .text_size(px(14.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                    .child(icon(PLUS, 16.0, p.text_secondary))
                    .child("Create channel"),
                PopoverKind::Add,
                cx,
            ));

            let mut mixes_strip = div()
                .id("mx-mix-strip")
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_row()
                .items_start()
                .gap(px(GAP))
                .overflow_x_scroll()
                .when(page_has_v_overflow, |d| d.restrict_scroll_to_axis())
                .track_scroll(&self.matrix_mix_scroll);

            for &col in &columns {
                let mut column = div()
                    .flex_none()
                    .w(px(mix_col_w))
                    .flex()
                    .flex_col()
                    .gap(px(GAP));
                for ch in &visible {
                    column = column.child(self.render_matrix_cell(ch, col, &p, cx));
                }
                mixes_strip = mixes_strip.child(column);
            }

            let mut plus_col = div()
                .flex_none()
                .w(px(PLUS_W))
                .flex()
                .flex_col()
                .gap(px(GAP));
            for _ in &visible {
                plus_col = plus_col.child(div().flex_none().w(px(PLUS_W)).h(px(ROW_H)));
            }
            mixes_strip = mixes_strip.child(plus_col);

            let mix_scroll_for_wheel = self.matrix_mix_scroll.clone();
            let page_scroll_for_wheel = self.matrix_page_scroll.clone();
            mixes_strip =
                mixes_strip.on_scroll(cx.listener(move |_, ev: &ScrollEvent, window, cx| {
                    let max_x = f32::from(mix_scroll_for_wheel.max_offset().x).max(0.0);
                    if max_x <= 0.5 {
                        return;
                    }
                    let page_v = f32::from(page_scroll_for_wheel.max_offset().y) > 1.0;
                    let delta = ev.delta.pixel_delta(window.line_height());
                    let has_x = f32::from(delta.x).abs() > 0.01;
                    let has_y = f32::from(delta.y).abs() > 0.01;
                    if has_x || (!page_v && has_y) {
                        shift_scroll_x(&mix_scroll_for_wheel, 0.0);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }));

            div()
                .w_full()
                .flex()
                .items_start()
                .gap(px(GAP))
                .child(col0)
                .child(mixes_strip)
                .into_any_element()
        };

        let footer_scrollbar = (!visible.is_empty() && mixes_overflow).then(|| {
            div()
                .flex_none()
                .w_full()
                .px(px(28.0))
                .pt(px(GAP))
                .pb(px(16.0))
                .flex()
                .items_center()
                .gap(px(GAP))
                .child(div().flex_none().w(px(COL0_W)).h(px(28.0)))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(self.render_matrix_mix_scrollbar(
                            avail_mixes_w,
                            total_mixes_w,
                            effective_max_x,
                            mix_col_w + GAP,
                            &p,
                            cx,
                        )),
                )
        });

        let diag_banner = self.render_mixer_diagnostic_banner(&p, cx).map(|b| {
            div()
                .flex_none()
                .w_full()
                .px(px(28.0))
                .pt(px(10.0))
                .child(b)
        });

        div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .child(self.render_matrix_top_bar(&p, cx))
            .children(diag_banner)
            .children(pinned_header_bar)
            .child(
                div()
                    .id("mx-scroll")
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&self.matrix_page_scroll)
                    .on_scroll(cx.listener(|view, _, _, _| {
                        clamp_scroll_y(&view.matrix_page_scroll);
                    }))
                    .px(px(28.0))
                    .when(visible.is_empty(), |d| d.pt(px(16.0)))
                    .pb(px(if !visible.is_empty() && mixes_overflow {
                        12.0
                    } else {
                        24.0
                    }))
                    .child(grid),
            )
            .children(footer_scrollbar)
    }

    fn render_matrix_mix_scrollbar(
        &self,
        avail_mixes_w: f32,
        total_mixes_w: f32,
        effective_max_x: f32,
        scroll_step_px: f32,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let offset_x = f32::from(self.matrix_mix_scroll.offset().x);
        let at_start = offset_x >= -1.0;
        let at_end = effective_max_x > 0.5 && offset_x <= -effective_max_x + 1.0;
        let step = scroll_step_px.max(120.0);
        // Subtract `<` (24px), `>` (24px), and two 8px gaps (16px) for track width estimate.
        let est_track_w = (avail_mixes_w - 64.0).max(40.0);
        let track_bounds: Rc<Cell<Bounds<Pixels>>> = Rc::new(Cell::new(Bounds::default()));
        let b_paint = track_bounds.clone();
        let b_down = track_bounds.clone();
        let b_move = track_bounds;
        let thumb_ratio = (avail_mixes_w / total_mixes_w.max(1.0)).clamp(0.08, 1.0);
        let (thumb_left, thumb_w) =
            horizontal_scrollbar_thumb(est_track_w, avail_mixes_w, total_mixes_w, offset_x);
        let scroll_down = self.matrix_mix_scroll.clone();
        let scroll_move = self.matrix_mix_scroll.clone();

        let scrub_to = move |scroll: &gpui::ScrollHandle, b: Bounds<Pixels>, x: Pixels| {
            let tw = f32::from(b.size.width);
            if tw <= 1.0 {
                return;
            }
            let min_thumb = 36.0f32.min(tw);
            let tw_thumb = (thumb_ratio * tw).clamp(min_thumb, tw);
            let travel = (tw - tw_thumb).max(1.0);
            let rel = (f32::from(x) - f32::from(b.origin.x) - tw_thumb / 2.0).clamp(0.0, travel);
            let progress = rel / travel;
            set_scroll_x(scroll, -progress * effective_max_x, effective_max_x);
        };

        div()
            .w_full()
            .h(px(28.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                icon_button(
                    "mx-scroll-left",
                    CHEVRON_LEFT,
                    if at_start {
                        p.text_muted
                    } else {
                        p.text_secondary
                    },
                    p,
                )
                .size(px(24.0))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .when(at_start, |d| d.opacity(0.45))
                .on_click(cx.listener(move |view, _, _, cx| {
                    let cur = f32::from(view.matrix_mix_scroll.offset().x);
                    set_scroll_x(&view.matrix_mix_scroll, cur + step, effective_max_x);
                    cx.notify();
                })),
            )
            .child(
                div()
                    .id("mx-mix-scrollbar")
                    .relative()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(18.0))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            scrub_to(&scroll_down, b_down.get(), ev.position.x);
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |_, ev: &MouseMoveEvent, _, cx| {
                        if ev.dragging() {
                            scrub_to(&scroll_move, b_move.get(), ev.position.x);
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(6.0))
                            .rounded(px(RADIUS_PILL))
                            .bg(p.bg_surface)
                            .border_1()
                            .border_color(p.border_subtle)
                            .overflow_hidden()
                            .child(
                                canvas(
                                    move |b, _, _| {
                                        b_paint.set(b);
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .inset_0(),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(0.0))
                                    .bottom(px(0.0))
                                    .left(px(thumb_left))
                                    .w(px(thumb_w))
                                    .rounded(px(RADIUS_PILL))
                                    .bg(alpha(p.text_secondary, 0.45))
                                    .hover(|s| s.bg(alpha(p.text_primary, 0.70))),
                            ),
                    ),
            )
            .child(
                icon_button(
                    "mx-scroll-right",
                    CHEVRON_RIGHT,
                    if at_end {
                        p.text_muted
                    } else {
                        p.text_secondary
                    },
                    p,
                )
                .size(px(24.0))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .when(at_end, |d| d.opacity(0.45))
                .on_click(cx.listener(move |view, _, _, cx| {
                    let cur = f32::from(view.matrix_mix_scroll.offset().x);
                    set_scroll_x(&view.matrix_mix_scroll, cur - step, effective_max_x);
                    cx.notify();
                })),
            )
    }

    fn render_matrix_top_bar(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let target = self
            .state
            .master
            .effective_audition_target(&self.state.custom_mixes);
        let outputs = self.devices_in(AudioDirection::Output);
        let (device, device_popover) = audition_target_device_display(
            &self.state.master,
            &self.state.custom_mixes,
            &outputs,
            target,
        );
        let rec = self.recorder.is_recording;

        let listening = Self::popover_opener(
            bar_pill("mx-listening", p)
                .child(div().text_color(p.text_secondary).child("Listening to"))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(audition_target_label(
                            &self.state.master,
                            &self.state.custom_mixes,
                            target,
                        )),
                )
                .child(icon(CHEVRON_DOWN, 14.0, p.text_muted)),
            PopoverKind::ListeningMix,
            cx,
        );
        let on_device = Self::popover_opener(
            bar_pill("mx-on-device", p)
                .max_w(px(360.0))
                .child(div().flex_none().text_color(p.text_secondary).child("on"))
                .child(
                    div()
                        .min_w(px(0.0))
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(device),
                )
                .child(icon(CHEVRON_DOWN, 14.0, p.text_muted)),
            device_popover,
            cx,
        );

        let has_speakers = self.has_secondary_speakers();
        let dual_mode = self.state.master.dual_output_mode;
        let dual_out_pill = has_speakers.then(|| {
            let out_primary: ViewAction =
                Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Primary, cx));
            let out_secondary: ViewAction =
                Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Secondary, cx));
            let out_both: ViewAction =
                Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Both, cx));
            div()
                .id("mx-dual-out-wrap")
                .flex_none()
                .h(px(36.0))
                .pl(px(12.0))
                .pr(px(6.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .rounded(px(RADIUS_PILL))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(p.text_secondary)
                        .child("Out"),
                )
                .child(segmented_compact(
                    "mx-dual-out",
                    vec![
                        (
                            "IEM".into(),
                            dual_mode == DualOutputMode::Primary,
                            out_primary,
                        ),
                        (
                            "Speakers".into(),
                            dual_mode == DualOutputMode::Secondary,
                            out_secondary,
                        ),
                        ("Both".into(), dual_mode == DualOutputMode::Both, out_both),
                    ],
                    p,
                    cx,
                ))
        });

        let rec_btn = bar_pill("mx-rec", p)
            .font_weight(FontWeight::SEMIBOLD)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, _, cx| view.toggle_recording(cx)))
            .map(|d| {
                if rec {
                    d.text_color(p.danger)
                        .font_family(MONO_FONT_FAMILY)
                        .font_features(tabular_nums())
                        .child(div().size(px(8.0)).rounded(px(RADIUS_PILL)).bg(p.danger))
                        .child(format_duration_ms(self.recorder.elapsed_ms))
                        .child(icon(STOP_SQUARE, 14.0, p.danger))
                } else {
                    d.text_color(p.text_primary)
                        .child(icon(RECORD_DOT, 16.0, p.danger))
                        .child("Record")
                }
            });

        let spectrum_pill = div()
            .flex_none()
            .w(px(120.0))
            .h(px(36.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .rounded(px(RADIUS_PILL))
            .bg(p.bg_inset)
            .border_1()
            .border_color(p.border_subtle)
            .overflow_hidden()
            .child(self.meter_cache.master_spectrum_matrix.clone());

        div()
            .flex_none()
            .w_full()
            .px(px(28.0))
            .pt(px(20.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .child(
                div()
                    .flex_none()
                    .text_size(px(26.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(p.text_primary)
                    .child("Mixer"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(10.0))
                    .child(listening)
                    .child(on_device)
                    .children(dual_out_pill)
                    .child(spectrum_pill)
                    .child(self.render_layout_switcher(MixerLayout::Matrix, cx))
                    .child(rec_btn),
            )
    }

    fn render_matrix_channel(
        &self,
        ch: &ChannelState,
        visible_mixes: &[MixColumnId],
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = ch.id;
        let selected = self.selected_channel == Some(id);
        let has_routes = ch.has_any_routed_mix(visible_mixes);
        let all_muted = ch.all_routed_muted(visible_mixes);
        let master_gain = ch.master_fader_gain_db(visible_mixes);
        let fx_on = fx_active(ch);
        let col = MixColumn::My;

        let pro = self.is_pro();
        let renaming = self.focused_field == Some(TextFieldId::ChannelRename(id))
            && !matches!(self.popover, Some((PopoverKind::ChannelMenu(_), _)));
        let ch_name = ch.name.clone();
        let drag_name = ch_name.clone();
        let drag_palette = *p;
        let accent = p.accent;
        let hover_bg = p.bg_hover;

        let name_row: gpui::AnyElement = if renaming {
            text_input(
                eid("mx-rename", ch, col),
                TextFieldId::ChannelRename(id),
                &self.rename_draft,
                "Channel name",
                None,
                true,
                p,
                cx,
            )
            .h(px(24.0))
            .px(px(6.0))
            .into_any_element()
        } else {
            let dbl_name = ch_name.clone();
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .id(eid("mx-name", ch, col))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |view, ev: &MouseDownEvent, window, cx| {
                                view.select_channel(id, cx);
                                if ev.click_count >= 2 {
                                    cx.stop_propagation();
                                    window.focus(&view.focus_handle, cx);
                                    view.start_channel_rename(id, &dbl_name, cx);
                                }
                            }),
                        )
                        .child(ch_name),
                )
                .child(Self::popover_opener(
                    glyph_btn(eid("mx-menu", ch, col), MORE, p.text_muted, p).size(px(22.0)),
                    PopoverKind::ChannelMenu(id),
                    cx,
                ))
                .into_any_element()
        };

        let mut mute_btn = glyph_btn(
            eid("mx-mute", ch, col),
            if all_muted { VOLUME_MUTED } else { VOLUME },
            if all_muted {
                p.danger
            } else if has_routes {
                p.text_secondary
            } else {
                p.text_muted
            },
            p,
        );
        if all_muted {
            mute_btn = mute_btn.border_1().border_color(p.muted_border);
        }
        if has_routes {
            mute_btn = mute_btn
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, _, cx| view.toggle_channel_mute_all(id, cx)));
        } else {
            mute_btn = mute_btn.opacity(0.4);
        }

        tile(eid("mx-ch", ch, col), p)
            .w_full()
            .h(px(ROW_H))
            .pl(px(6.0))
            .pr(px(14.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .border_1()
            .border_color(if selected {
                alpha(p.accent, 0.72)
            } else {
                gpui::transparent_black()
            })
            .cursor_grab()
            .on_click(cx.listener(move |view, _, _, cx| view.select_channel(id, cx)))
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
            .child(
                div()
                    .flex_none()
                    .w(px(12.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.45)
                    .child(icon(GRIP_VERTICAL, 12.0, p.text_muted)),
            )
            .child(Self::popover_opener(
                div()
                    .id(eid("mx-src", ch, col))
                    .flex_none()
                    .size(px(42.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .child(channel_avatar(ch, 42.0, p)),
                PopoverKind::ChannelSource(id),
                cx,
            ))
            .child(
                div()
                    .flex_none()
                    .w(px(94.0))
                    .ml(px(2.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(name_row)
                    .when(pro, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(self.meter_cache.live_peak_badge(
                                    id,
                                    PeakBadgeVariant::MatrixRow,
                                    cx,
                                ))
                                .child(
                                    div()
                                        .id(eid("mx-phase", ch, col))
                                        .px(px(4.0))
                                        .h(px(15.0))
                                        .flex()
                                        .items_center()
                                        .rounded(px(4.0))
                                        .bg(if ch.phase_invert {
                                            alpha(p.danger, 0.24)
                                        } else {
                                            p.bg_inset
                                        })
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if ch.phase_invert {
                                            p.danger
                                        } else {
                                            p.text_muted
                                        })
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.select_channel(id, cx);
                                            view.toggle_channel_phase(id, cx);
                                        }))
                                        .child("Ø"),
                                ),
                        )
                    }),
            )
            .child(mute_btn)
            .child(self.meter_cache.live_capsule_fader(
                CapsuleKey::ChannelMaster(id),
                eid("mx-fader", ch, col),
                gain_db_to_ratio(master_gain),
                Some(MeterSource::Channel(id)),
                all_muted || !has_routes,
                false,
                cx,
                move |view, input, cx| view.channel_master_slider_input(id, input, cx),
            ))
            .child(Self::popover_opener(
                glyph_btn(
                    eid("mx-fx", ch, col),
                    WAVEFORM,
                    if fx_on { p.text_accent } else { p.text_muted },
                    p,
                )
                .when(fx_on, |d| d.bg(p.accent_subtle)),
                PopoverKind::ChannelEffects(id),
                cx,
            ))
    }

    fn render_mix_header(
        &self,
        col: MixColumn,
        outputs: &[AudioDeviceInfo],
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let audition_target = self
            .state
            .master
            .effective_audition_target(&self.state.custom_mixes);
        let bus_device = |bus: BananaBus| {
            device_display_name(
                self.state.master.bus(bus).output_device_id.as_deref(),
                outputs,
                "System default",
            )
        };
        let my_glyph = if self.has_secondary_speakers() {
            IEM_EARPHONE
        } else {
            HEADPHONES
        };
        let (name, subtitle, glyph, tint, listened, master_gain, master_muted, meter_src) =
            match col {
                MixColumn::My => {
                    let bus = self.state.master.bus(BananaBus::A1);
                    (
                        self.state.master.monitor_display_name().to_owned(),
                        bus_device(BananaBus::A1),
                        my_glyph,
                        p.text_accent,
                        matches!(
                            audition_target,
                            AuditionTarget::Monitor | AuditionTarget::Both
                        ),
                        bus.gain_db,
                        bus.muted,
                        MeterSource::MonitorMaster,
                    )
                }
                MixColumn::Stream => {
                    let bus = self.state.master.bus(BananaBus::B1);
                    (
                        self.state.master.stream_display_name().to_owned(),
                        bus_device(BananaBus::B1),
                        BROADCAST,
                        p.success,
                        matches!(
                            audition_target,
                            AuditionTarget::Stream | AuditionTarget::Both
                        ),
                        bus.gain_db,
                        bus.muted,
                        MeterSource::StreamMaster,
                    )
                }
                MixColumn::Custom(id) => {
                    let mix = self.state.custom_mixes.iter().find(|m| m.id == id);
                    (
                        mix.map_or_else(|| "Custom Mix".to_owned(), |m| m.name.clone()),
                        device_display_name(
                            mix.and_then(|m| m.output_device_id.as_deref()),
                            outputs,
                            "System default",
                        ),
                        SLIDERS,
                        mix.map(|m| parse_hex_color(&m.color_accent, p.text_secondary))
                            .unwrap_or(p.text_secondary),
                        audition_target == AuditionTarget::Custom { id },
                        mix.map_or(0.0, |m| m.gain_db),
                        mix.is_some_and(|m| m.muted),
                        MeterSource::CustomMix(id),
                    )
                }
            };

        let tag = col.tag();
        let col_id = col.target().to_column_id();
        let drag_mix_name = name.clone();
        let drag_palette = *p;
        let accent = p.accent;
        let top_main = div()
            .id(ElementId::Name(format!("mx-head-top-{tag}").into()))
            .flex_1()
            .min_w(px(0.0))
            .pl(px(8.0))
            .pr(px(6.0))
            .pt(px(10.0))
            .pb(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_grab()
            .hover(|s| s.bg(p.bg_hover))
            .child(
                div()
                    .flex_none()
                    .w(px(10.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.45)
                    .child(icon(GRIP_VERTICAL, 12.0, p.text_muted)),
            )
            .child(
                div()
                    .flex_none()
                    .size(px(32.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .bg(p.bg_elevated)
                    .child(icon(glyph, 16.0, tint)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child(name),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(p.text_muted)
                            .child(subtitle),
                    ),
            );

        let click_target = match col {
            MixColumn::My => AuditionTarget::Monitor,
            MixColumn::Stream => AuditionTarget::Stream,
            MixColumn::Custom(id) => AuditionTarget::Custom { id },
        };
        let top_main = top_main.on_click(cx.listener(move |view, _, _, cx| {
            view.set_audition_target(click_target, cx);
        }));

        let menu_btn = Self::popover_opener(
            glyph_btn(
                ElementId::Name(format!("mx-head-menu-{tag}").into()),
                MORE,
                p.text_muted,
                p,
            )
            .size(px(24.0)),
            PopoverKind::MixMenu(col.target()),
            cx,
        );

        let top_row = div()
            .w_full()
            .pr(px(8.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(top_main)
            .child(menu_btn);

        let master_mute = div()
            .id(ElementId::Name(format!("mx-head-mute-{tag}").into()))
            .flex_none()
            .size(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .cursor_pointer()
            .hover(|s| s.bg(p.bg_hover))
            .when(master_muted, |d| d.border_1().border_color(p.muted_border))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| view.toggle_mix_header_mute(col_id, cx)))
            .child(icon(
                if master_muted { VOLUME_MUTED } else { VOLUME },
                14.0,
                if master_muted {
                    p.danger
                } else {
                    p.text_secondary
                },
            ));

        let master_row = div()
            .w_full()
            .px(px(14.0))
            .pb(px(10.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(master_mute)
            .child(self.meter_cache.live_capsule_fader(
                CapsuleKey::MixHeader(col_id),
                ElementId::Name(format!("mx-head-fdr-{tag}").into()),
                gain_db_to_ratio(master_gain),
                Some(meter_src),
                master_muted,
                true,
                cx,
                move |view, input, cx| view.mix_header_slider_input(col_id, input, cx),
            ))
            .when(self.is_pro(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .w(px(54.0))
                        .whitespace_nowrap()
                        .text_right()
                        .text_size(px(10.5))
                        .font_family(MONO_FONT_FAMILY)
                        .font_features(tabular_nums())
                        .text_color(if master_muted {
                            p.text_muted
                        } else {
                            p.text_secondary
                        })
                        .child(format_db(master_gain)),
                )
            });

        tile(ElementId::Name(format!("mx-head-{tag}").into()), p)
            .relative()
            .overflow_hidden()
            .w_full()
            .h(px(HEADER_H))
            .flex()
            .flex_col()
            .justify_between()
            .on_drag(
                DragMixColumn {
                    col: col_id,
                    name: drag_mix_name,
                },
                move |drag, _, _, cx| drag_badge_view(drag.name.clone(), &drag_palette, cx),
            )
            .drag_over::<DragMixColumn>(move |style, dragged, _, _| {
                if dragged.col != col_id {
                    style.border_2().border_color(accent)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |view, dragged: &DragMixColumn, _, cx| {
                view.reorder_mix_column_to(dragged.col, col_id, cx);
            }))
            .child(top_row)
            .child(master_row)
            .when(listened, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(3.0))
                        .bg(p.success),
                )
            })
    }

    fn render_matrix_cell(
        &self,
        ch: &ChannelState,
        col: MixColumn,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = ch.id;
        let col_id = col.target().to_column_id();
        let (cell, gain) = channel_cell(ch, col);
        let pro = self.is_pro();
        let group = format!("mx-cell-g-{}-{}", id.0, col.tag());
        let base = tile(eid("mx-cell", ch, col), p)
            .group(group.clone())
            .w_full()
            .h(px(ROW_H))
            .px(px(if pro { 10.0 } else { 12.0 }))
            .flex()
            .items_center()
            .gap(px(if pro { 6.0 } else { 8.0 }));

        if cell == MatrixCell::Unrouted {
            return base
                .justify_center()
                .bg(p.bg_inset)
                .border_1()
                .border_color(p.border_subtle)
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover).border_color(p.border_default))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.set_channel_mix_routed(id, col_id, true, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .opacity(0.42)
                        .group_hover(group, |s| s.opacity(1.0))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child(icon(PLUS, 13.0, p.text_secondary))
                        .child("Route"),
                );
        }

        let muted = cell == MatrixCell::Muted;
        let mute_btn = glyph_btn(
            eid("mx-cell-mute", ch, col),
            if muted { VOLUME_MUTED } else { VOLUME },
            if muted { p.danger } else { p.text_secondary },
            p,
        )
        .when(muted, |d| d.border_1().border_color(p.muted_border))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |view, _, _, cx| {
            view.toggle_channel_mix_mute(id, col_id, cx);
        }));

        // Dedicated inline right-aligned unroute slot: never overlaps the fader or Pro dB readout
        // and never uses `.invisible()` (which leaves phantom ghost hitboxes in GPUI).
        let unroute_btn = div()
            .id(eid("mx-cell-unroute", ch, col))
            .flex_none()
            .size(px(20.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_PILL))
            .opacity(0.32)
            .group_hover(group, |s| s.opacity(1.0))
            .cursor_pointer()
            .hover(|s| s.bg(p.bg_hover))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| {
                view.set_channel_mix_routed(id, col_id, false, cx);
            }))
            .child(icon(WIN_CLOSE, 11.0, p.text_muted));

        base.when(muted, |d| d.bg(p.muted_surface))
            .on_click(cx.listener(move |view, _, _, cx| view.select_channel(id, cx)))
            .child(mute_btn)
            .child(
                self.meter_cache
                    .live_capsule_fader(
                        CapsuleKey::ChannelCell(id, col_id),
                        eid("mx-cell-fader", ch, col),
                        gain_db_to_ratio(gain),
                        Some(MeterSource::Channel(id)),
                        muted,
                        false,
                        cx,
                        move |view, input, cx| view.channel_mix_slider_input(id, col_id, input, cx),
                    )
                    .min_w(px(96.0)),
            )
            .when(pro, |d| {
                d.child(
                    div()
                        .flex_none()
                        .w(px(54.0))
                        .whitespace_nowrap()
                        .text_right()
                        .text_size(px(11.0))
                        .font_family(MONO_FONT_FAMILY)
                        .font_features(tabular_nums())
                        .text_color(if muted {
                            p.text_muted
                        } else {
                            p.text_secondary
                        })
                        .child(format_db(gain)),
                )
            })
            .child(unroute_btn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{ChannelConfig, ChannelKind, ChannelMixSend};
    use uuid::Uuid;

    #[test]
    fn routing_cells_resolve_active_muted_and_unrouted() {
        assert_eq!(MatrixCell::resolve(true, false), MatrixCell::Active);
        assert_eq!(MatrixCell::resolve(true, true), MatrixCell::Muted);
        assert_eq!(MatrixCell::resolve(false, true), MatrixCell::Unrouted);
        assert_eq!(MatrixCell::resolve(false, false), MatrixCell::Unrouted);

        let mut ch = ChannelState::from_config(
            ChannelConfig {
                name: "Mic".into(),
                kind: ChannelKind::Mic,
                input_device_id: None,
                color_accent: None,
                source: None,
            },
            0,
        );
        ch.route_to_monitor = true;
        ch.monitor_muted = false;
        ch.monitor_gain_db = -6.0;
        ch.route_to_stream = true;
        ch.stream_muted = true;
        assert_eq!(channel_cell(&ch, MixColumn::My), (MatrixCell::Active, -6.0));
        assert_eq!(channel_cell(&ch, MixColumn::Stream).0, MatrixCell::Muted);
        ch.route_to_stream = false;
        assert_eq!(channel_cell(&ch, MixColumn::Stream).0, MatrixCell::Unrouted);

        // Custom mixes: no stored send = unrouted; stored sends honor routed/muted/gain.
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        assert_eq!(
            channel_cell(&ch, MixColumn::Custom(a)).0,
            MatrixCell::Unrouted
        );
        ch.custom_sends = vec![
            ChannelMixSend {
                mix_id: a,
                gain_db: -3.0,
                muted: false,
                routed: true,
            },
            ChannelMixSend {
                mix_id: b,
                gain_db: 0.0,
                muted: true,
                routed: true,
            },
        ];
        assert_eq!(
            channel_cell(&ch, MixColumn::Custom(a)),
            (MatrixCell::Active, -3.0)
        );
        assert_eq!(channel_cell(&ch, MixColumn::Custom(b)).0, MatrixCell::Muted);
    }

    #[test]
    fn matrix_column_width_stretches_edge_to_edge_and_clamps_on_overflow() {
        use crate::ui::design::tokens::{SIDEBAR_COLLAPSED_PX, SIDEBAR_WIDTH_PX};

        // 1280px compact window (collapsed 56px sidebar), 2 mixes -> fills exact 1168px interior.
        let w_1280 = matrix_mix_col_width(1280.0, SIDEBAR_COLLAPSED_PX, 2);
        assert_eq!(w_1280, 373.0);
        assert_eq!(
            COL0_W + PLUS_W + 3.0 * GAP + 2.0 * w_1280,
            1280.0 - SIDEBAR_COLLAPSED_PX - OUTER_PAD_X
        );

        // 1920px maximized (auto-expanded 224px sidebar), 2 mixes -> fills exact 1640px interior.
        let w_1920_2 = matrix_mix_col_width(1920.0, SIDEBAR_WIDTH_PX, 2);
        assert_eq!(w_1920_2, 609.0);
        assert_eq!(
            COL0_W + PLUS_W + 3.0 * GAP + 2.0 * w_1920_2,
            1920.0 - SIDEBAR_WIDTH_PX - OUTER_PAD_X
        );

        // 1920px maximized with 3 mixes stretches smoothly without exceeding available width.
        let w_1920_3 = matrix_mix_col_width(1920.0, SIDEBAR_WIDTH_PX, 3);
        assert_eq!(w_1920_3, 402.0);
        assert!(
            COL0_W + PLUS_W + 4.0 * GAP + 3.0 * w_1920_3 <= 1920.0 - SIDEBAR_WIDTH_PX - OUTER_PAD_X
        );

        // 6+ mixes at 1920px clamp to MIN_MIX_W (220px) so horizontal scrolling engages smoothly.
        assert_eq!(matrix_mix_col_width(1920.0, SIDEBAR_WIDTH_PX, 6), MIN_MIX_W);
        assert_eq!(matrix_mix_col_width(1920.0, SIDEBAR_WIDTH_PX, 8), MIN_MIX_W);

        // Non-finite or zero-mix inputs never panic or underflow.
        assert_eq!(matrix_mix_col_width(f32::NAN, 56.0, 2), MIN_MIX_W);
        assert!(matrix_mix_col_width(1920.0, SIDEBAR_WIDTH_PX, 0) >= MIN_MIX_W);
    }

    #[test]
    fn audition_device_label_shows_both_physical_outputs_when_listening_to_both() {
        let outputs = vec![
            AudioDeviceInfo {
                id: "sg-286".into(),
                name: "Speakers (2- SG-286)".into(),
                direction: AudioDirection::Output,
                is_default: true,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "focusrite".into(),
                name: "Speakers (2- Focusrite USB Audio)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "vbcable".into(),
                name: "CABLE Input (VB-Audio Virtual Cable)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
        ];

        let mut master = MasterBusState::default();
        master.monitor.output_device_id = None; // resolves to default sg-286
        master.stream.output_device_id = Some("focusrite".into());

        // Distinct physical A1 + B1 under Both -> displays both compact names.
        let (label, popover) =
            audition_target_device_display(&master, &[], &outputs, AuditionTarget::Both);
        assert_eq!(label, "2- SG-286 + 2- Focusrite USB Audio");
        assert_eq!(popover, PopoverKind::OutputDevice(BananaBus::A1));

        // Virtual B1 under Both -> keeps single A1 listening output name.
        master.stream.output_device_id = Some("vbcable".into());
        let (label, _) =
            audition_target_device_display(&master, &[], &outputs, AuditionTarget::Both);
        assert_eq!(label, "Speakers (2- SG-286)");

        // Same device on A1 & B1 under Both -> no duplicate "X + X".
        master.stream.output_device_id = Some("sg-286".into());
        let (label, _) =
            audition_target_device_display(&master, &[], &outputs, AuditionTarget::Both);
        assert_eq!(label, "Speakers (2- SG-286)");
    }

    #[test]
    fn horizontal_scrollbar_thumb_tracks_offset_and_clamps_bounds() {
        // Content fits viewport -> full-width thumb at 0.
        assert_eq!(
            horizontal_scrollbar_thumb(600.0, 600.0, 500.0, 0.0),
            (0.0, 600.0)
        );

        // 50% viewport visible -> half-width thumb moves from 0 to 300 as offset goes 0 -> -600.
        assert_eq!(
            horizontal_scrollbar_thumb(600.0, 600.0, 1200.0, 0.0),
            (0.0, 300.0)
        );
        assert_eq!(
            horizontal_scrollbar_thumb(600.0, 600.0, 1200.0, -300.0),
            (150.0, 300.0)
        );
        assert_eq!(
            horizontal_scrollbar_thumb(600.0, 600.0, 1200.0, -600.0),
            (300.0, 300.0)
        );
        // Overscroll clamps cleanly.
        assert_eq!(
            horizontal_scrollbar_thumb(600.0, 600.0, 1200.0, -999.0),
            (300.0, 300.0)
        );
        assert_eq!(
            horizontal_scrollbar_thumb(600.0, 600.0, 1200.0, 50.0),
            (0.0, 300.0)
        );
    }

    #[test]
    fn pinned_header_offset_x_clamps_scroll_and_handles_edge_cases() {
        // At rest (0.0) and positive overscroll -> 0.0.
        assert_eq!(pinned_header_offset_x(0.0, 400.0), 0.0);
        assert_eq!(pinned_header_offset_x(25.0, 400.0), 0.0);

        // Mid-scroll tracks offset verbatim within [-effective_max_x, 0.0].
        assert_eq!(pinned_header_offset_x(-160.0, 400.0), -160.0);
        assert_eq!(pinned_header_offset_x(-400.0, 400.0), -400.0);

        // Negative overscroll clamps cleanly to -effective_max_x.
        assert_eq!(pinned_header_offset_x(-650.0, 400.0), -400.0);

        // Non-overflowing states (effective_max_x <= 0.5) always return 0.0.
        assert_eq!(pinned_header_offset_x(-120.0, 0.0), 0.0);
        assert_eq!(pinned_header_offset_x(-120.0, 0.5), 0.0);
        assert_eq!(pinned_header_offset_x(-120.0, -10.0), 0.0);

        // Non-finite inputs never propagate NaN/Inf.
        assert_eq!(pinned_header_offset_x(f32::NAN, 400.0), 0.0);
        assert_eq!(pinned_header_offset_x(f32::INFINITY, 400.0), 0.0);
        assert_eq!(pinned_header_offset_x(f32::NEG_INFINITY, 400.0), 0.0);
        assert_eq!(pinned_header_offset_x(-100.0, f32::NAN), 0.0);
        assert_eq!(pinned_header_offset_x(-100.0, f32::INFINITY), 0.0);
    }
}
