//! Shared Apple-style controls: pill sliders, switches, segmented controls, buttons, menu rows.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::assets::IconName;
use gpui::{
    canvas, div, ease_out_quint, prelude::*, px, relative, Animation, AnimationExt, Bounds,
    Context, Div, ElementId, FontWeight, Hsla, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, ScrollDelta, ScrollEvent, SharedString, Stateful,
};

use crate::domain::models::{ChannelId, MixId};
use crate::ui::design::icons::{icon, CHECK};
use crate::ui::design::theme::{alpha, ink_on, Palette};
use crate::ui::design::tokens::{CONTROL_SM_PX, RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL, SPACE_3};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_CONTROL};
use crate::ui::state::MixerView;

/// Identifies which single-line text input inside `MixerView` currently owns keyboard typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFieldId {
    SourceSearch,
    PluginSearch,
    ChannelRename(ChannelId),
    PadName,
    PadPath,
    NewMixName,
    MixRename(MixId),
    VstScanPath,
}

/// Normalized slider gesture forwarded to the owning view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SliderInput {
    /// Absolute travel in `[0, 1]` from a click or drag.
    Set(f32),
    /// Wheel notch: `+1.0` up/right, `-1.0` down/left.
    Step(f32),
    /// Double-click: return to the control's default (unity / center).
    Reset,
}

pub type SliderHandler = Rc<dyn Fn(&mut MixerView, SliderInput, &mut Context<MixerView>)>;
pub type ViewAction = Rc<dyn Fn(&mut MixerView, &mut Context<MixerView>)>;

const THUMB: f32 = 16.0;
const TRACK: f32 = 8.0;

/// Pill slider (8px track, accent fill, 16px white thumb). Click, drag, scroll, double-click reset.
/// Vertical sliders stretch to their parent's height; horizontal ones to its width.
pub fn slider(
    id: impl Into<ElementId>,
    vertical: bool,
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
    let to_ratio = move |b: Bounds<Pixels>, pos: gpui::Point<Pixels>| -> Option<f32> {
        let (len, offset) = if vertical {
            (b.size.height.as_f32(), (pos.y - b.origin.y).as_f32())
        } else {
            (b.size.width.as_f32(), (pos.x - b.origin.x).as_f32())
        };
        (len > 1.0).then(|| {
            let r = (offset / len).clamp(0.0, 1.0);
            if vertical {
                1.0 - r
            } else {
                r
            }
        })
    };

    let (h_down, b_down) = (handler.clone(), bounds.clone());
    let (h_move, b_move) = (handler.clone(), bounds.clone());
    let b_paint = bounds.clone();

    let track = div()
        .absolute()
        .rounded(px(RADIUS_PILL))
        .bg(p.bg_inset)
        .border_1()
        .border_color(p.bg_subtle)
        .child({
            let f = div().absolute().rounded(px(RADIUS_PILL)).bg(fill);
            if vertical {
                f.bottom_0().left_0().w_full().h(relative(ratio))
            } else {
                f.top_0().left_0().h_full().w(relative(ratio))
            }
        });
    let track = if vertical {
        track
            .top_0()
            .bottom_0()
            .left(relative(0.5))
            .ml(px(-TRACK / 2.0))
            .w(px(TRACK))
    } else {
        track
            .left_0()
            .right_0()
            .top(relative(0.5))
            .mt(px(-TRACK / 2.0))
            .h(px(TRACK))
    };

    let thumb = div()
        .size(px(THUMB))
        .flex_none()
        .rounded(px(RADIUS_PILL))
        .bg(p.white)
        .border_1()
        .border_color(alpha(p.text_muted, 0.35))
        .shadow_sm();
    let anchor = div().absolute().flex().items_center().justify_center();
    let anchor = if vertical {
        anchor.left_0().right_0().h(px(0.0)).bottom(relative(ratio))
    } else {
        anchor.top_0().bottom_0().w(px(0.0)).left(relative(ratio))
    };

    let inner = div()
        .relative()
        .size_full()
        .child(track)
        .child(anchor.child(thumb))
        .child(
            canvas(move |b, _, _| b_paint.set(b), |_, _, _, _| {})
                .absolute()
                .size_full(),
        );

    let outer = div().id(id).flex_none().cursor_pointer();
    let outer = if vertical {
        outer.w(px(24.0)).h_full().py(px(THUMB / 2.0))
    } else {
        outer.h(px(22.0)).w_full().px(px(THUMB / 2.0))
    };

    outer
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if ev.click_count >= 2 {
                    h_down(view, SliderInput::Reset, cx);
                } else if let Some(r) = to_ratio(b_down.get(), ev.position) {
                    h_down(view, SliderInput::Set(r), cx);
                }
            }),
        )
        .on_mouse_move(cx.listener(move |view, ev: &MouseMoveEvent, _, cx| {
            if ev.dragging() {
                if let Some(r) = to_ratio(b_move.get(), ev.position) {
                    h_move(view, SliderInput::Set(r), cx);
                }
            }
        }))
        .on_scroll(cx.listener(move |view, ev: &ScrollEvent, _, cx| {
            let d = match ev.delta {
                ScrollDelta::Lines(pt) => pt.y,
                ScrollDelta::Pixels(pt) => pt.y.as_f32() / 24.0,
            };
            if d.abs() > 0.01 {
                cx.stop_propagation();
                handler(view, SliderInput::Step(d.signum()), cx);
            }
        }))
        .child(inner)
}

/// iOS-style capsule switch (34×20).
pub fn switch(
    id: impl Into<ElementId>,
    on: bool,
    accent: Hsla,
    p: &Palette,
    cx: &mut Context<MixerView>,
    on_toggle: impl Fn(&mut MixerView, &mut Context<MixerView>) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .w(px(34.0))
        .h(px(20.0))
        .p(px(2.0))
        .flex()
        .items_center()
        .when(on, |d| d.justify_end())
        .rounded(px(RADIUS_PILL))
        .bg(if on { accent } else { p.bg_hover })
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |view, _, _, cx| on_toggle(view, cx)))
        .child(
            div()
                .size(px(16.0))
                .rounded(px(RADIUS_PILL))
                .bg(p.white)
                .shadow_sm(),
        )
}

/// Segmented control: `items` are `(label, active, action)`.
pub fn segmented(
    id: &'static str,
    items: Vec<(SharedString, bool, ViewAction)>,
    p: &Palette,
    cx: &mut Context<MixerView>,
) -> Div {
    segmented_sized(id, items, SPACE_3, CONTROL_SM_PX, TEXT_CONTROL, p, cx)
}

/// Compact segmented control for tight studio toolbars and the single-row Master Dock.
pub fn segmented_compact(
    id: &'static str,
    items: Vec<(SharedString, bool, ViewAction)>,
    p: &Palette,
    cx: &mut Context<MixerView>,
) -> Div {
    segmented_sized(id, items, 7.5, 21.0, 10.5, p, cx)
}

fn segmented_sized(
    id: &'static str,
    items: Vec<(SharedString, bool, ViewAction)>,
    pad_x: f32,
    height: f32,
    font_size: f32,
    p: &Palette,
    cx: &mut Context<MixerView>,
) -> Div {
    let mut row = div()
        .flex()
        .flex_row()
        .flex_none()
        .p(px(2.0))
        .gap(px(2.0))
        .rounded(px(RADIUS_CONTROL + 1.0))
        .bg(p.bg_inset)
        .border_1()
        .border_color(p.bg_subtle);
    for (idx, (label, active, action)) in items.into_iter().enumerate() {
        row = row.child(
            div()
                .id((id, idx))
                .px(px(pad_x))
                .h(px(height))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL - 1.0))
                .border_1()
                .text_size(px(font_size))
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
                .when(active, |d| {
                    d.bg(p.bg_elevated).border_color(p.border_default)
                })
                .when(!active, |d| {
                    d.border_color(gpui::transparent_black())
                        .hover(|s| s.text_color(p.text_primary))
                })
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, _, cx| action(view, cx)))
                .child(label),
        );
    }
    row
}

/// 28×28 borderless icon button with a hover plate; callers attach `on_click`.
pub fn icon_button(
    id: impl Into<ElementId>,
    data: IconName,
    tint: Hsla,
    p: &Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(28.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_CONTROL))
        .cursor_pointer()
        .hover(|s| s.bg(p.bg_hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(icon(data, 16.0, tint))
}

/// Capsule toggle pill (bus routes, Mono/Solo). Active = solid accent with contrast-safe ink.
pub fn toggle_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    accent: Hsla,
    p: &Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(22.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS_PILL))
        .text_size(px(TEXT_CAPTION))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .map(|d| {
            if active {
                d.bg(accent).text_color(ink_on(accent))
            } else {
                d.bg(p.bg_inset)
                    .text_color(p.text_secondary)
                    .border_1()
                    .border_color(p.border_subtle)
                    .hover(|s| s.bg(p.bg_hover))
            }
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(label.into())
}

/// Bordered 28px control-radius button with an optional leading icon; callers attach handlers.
pub fn button(
    id: impl Into<ElementId>,
    leading: Option<IconName>,
    label: impl Into<SharedString>,
    p: &Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(28.0))
        .px(px(10.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(p.bg_elevated)
        .border_1()
        .border_color(p.border_default)
        .text_size(px(TEXT_CONTROL))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_primary)
        .cursor_pointer()
        .hover(|s| s.bg(p.bg_hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when_some(leading, |d, data| {
            d.child(icon(data, 16.0, p.text_secondary))
        })
        .child(label.into())
}

/// Solid accent call-to-action button.
pub fn primary_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    p: &Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .h(px(30.0))
        .px(px(14.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(p.accent)
        .text_color(p.accent_fg)
        .text_size(px(TEXT_CONTROL))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|s| s.bg(p.accent_hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(label.into())
}

/// Popover/menu row with optional leading icon and trailing checkmark.
pub fn menu_item(
    id: impl Into<ElementId>,
    leading: Option<IconName>,
    label: impl Into<SharedString>,
    checked: bool,
    tint: Hsla,
    p: &Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .h(px(30.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .rounded(px(RADIUS_CONTROL - 2.0))
        .text_size(px(TEXT_CONTROL))
        .text_color(tint)
        .cursor_pointer()
        .hover(|s| s.bg(p.bg_hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .when_some(leading, |d, data| d.child(icon(data, 15.0, tint)))
        .child(div().flex_1().min_w(px(0.0)).truncate().child(label.into()))
        .when(checked, |d| d.child(icon(CHECK, 14.0, p.accent)))
}

/// Single-line Apple-Pro text input box driven by `MixerView`'s active `TextFieldId`.
#[allow(clippy::too_many_arguments)]
pub fn text_input(
    id: impl Into<ElementId>,
    field: TextFieldId,
    value: &str,
    placeholder: impl Into<SharedString>,
    leading: Option<IconName>,
    focused: bool,
    p: &Palette,
    cx: &mut Context<MixerView>,
) -> Stateful<Div> {
    let empty = value.is_empty();
    let display: SharedString = if empty {
        placeholder.into()
    } else {
        value.to_owned().into()
    };

    div()
        .id(id)
        .h(px(28.0))
        .px(px(9.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(p.bg_inset)
        .border_1()
        .border_color(if focused { p.accent } else { p.border_subtle })
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, _, _, cx| {
                cx.stop_propagation();
                view.focus_text_field(field, cx);
            }),
        )
        .when_some(leading, |d, data| {
            d.child(icon(
                data,
                13.0,
                if focused { p.accent } else { p.text_muted },
            ))
        })
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .items_center()
                .text_size(px(TEXT_CONTROL))
                .text_color(if empty { p.text_muted } else { p.text_primary })
                .truncate()
                .when(empty && focused, |d| {
                    d.child(
                        div()
                            .w(px(1.5))
                            .h(px(14.0))
                            .mr(px(2.0))
                            .bg(p.accent)
                            .flex_none(),
                    )
                })
                .child(display)
                .when(!empty && focused, |d| {
                    d.child(
                        div()
                            .w(px(1.5))
                            .h(px(14.0))
                            .ml(px(1.0))
                            .bg(p.accent)
                            .flex_none(),
                    )
                }),
        )
}

/// Gated in-flight skeleton rows (finite oneshot ease-out reveal, NEVER `.repeat()`).
/// Mount ONLY while `scanning_plugins` or `loading_apps` is `true`.
pub fn gated_skeleton_rows(
    prefix: &'static str,
    count: usize,
    nonce: u64,
    p: &Palette,
) -> impl IntoElement {
    let mut col = div().flex().flex_col().gap(px(8.0));
    for idx in 0..count {
        col = col.child(
            div()
                .h(px(40.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .gap(px(10.0))
                .rounded(px(RADIUS_CARD - 2.0))
                .bg(p.bg_inset)
                .border_1()
                .border_color(p.bg_subtle)
                .child(
                    div()
                        .size(px(22.0))
                        .rounded(px(6.0))
                        .bg(p.bg_elevated)
                        .flex_none(),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .w(relative(if idx % 2 == 0 { 0.55 } else { 0.42 }))
                                .h(px(9.0))
                                .rounded(px(RADIUS_PILL))
                                .bg(p.bg_elevated),
                        )
                        .child(
                            div()
                                .w(relative(0.28))
                                .h(px(7.0))
                                .rounded(px(RADIUS_PILL))
                                .bg(alpha(p.bg_elevated, 0.7)),
                        ),
                ),
        );
    }
    col.with_animation(
        ElementId::Name(format!("{prefix}-skel-{nonce}").into()),
        Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
        |el, delta| el.opacity(0.45 + 0.55 * delta),
    )
}

/// Muted uppercase-free section caption used in popovers and sheets.
pub fn caption(text: impl Into<SharedString>, p: &Palette) -> Div {
    div()
        .px(px(8.0))
        .pt(px(6.0))
        .pb(px(2.0))
        .text_size(px(TEXT_CAPTION))
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_muted)
        .child(text.into())
}

/// 1px hairline divider.
pub fn divider(p: &Palette) -> Div {
    div().my(px(4.0)).h(px(1.0)).w_full().bg(p.border_subtle)
}
