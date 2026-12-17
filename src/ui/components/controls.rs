//! Shared Apple-style controls: pill sliders, switches, segmented controls, buttons, menu rows.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::assets::IconName;
use gpui::{
    canvas, div, ease_out_quint, prelude::*, px, relative, Animation, AnimationExt, App, Bounds,
    Context, Div, ElementId, Entity, FontWeight, Hsla, IntoElement, MouseButton, MouseDownEvent,
    Pixels, Point, Render, ScrollDelta, ScrollEvent, SharedString, Stateful, Window,
};
use uuid::Uuid;

use crate::domain::models::{ChannelId, MixColumnId, MixId, OutputBus};
use crate::ui::design::icons::{icon, CHECK, GRIP_VERTICAL};
use crate::ui::design::theme::{alpha, ink_on, Palette};
use crate::ui::design::tokens::{CONTROL_SM_PX, RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL, SPACE_3};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_CONTROL};
use crate::ui::state::MixerView;

/// Drag payload for reordering mixer channels via native GPUI drag-and-drop.
#[derive(Debug, Clone)]
pub struct DragChannel {
    pub id: ChannelId,
    pub name: String,
}

/// Drag payload for reordering output mix columns across Matrix Mixer and Routing.
#[derive(Debug, Clone)]
pub struct DragMixColumn {
    pub col: MixColumnId,
    pub name: String,
}

/// Drag payload for reordering audio plugin chain slots on a channel.
#[derive(Debug, Clone)]
pub struct DragPluginSlot {
    pub channel_id: ChannelId,
    pub slot_id: Uuid,
    pub name: String,
}

/// Compact floating pill rendered under the pointer while dragging a channel, mix, or plugin slot.
pub struct DragBadge {
    label: SharedString,
    bg: Hsla,
    border: Hsla,
    text: Hsla,
    accent: Hsla,
}

impl Render for DragBadge {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.0))
            .py(px(6.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(self.bg)
            .border_1()
            .border_color(self.border)
            .shadow_md()
            .text_size(px(TEXT_CONTROL))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(self.text)
            .child(icon(GRIP_VERTICAL, 13.0, self.accent))
            .child(self.label.clone())
    }
}

/// Constructs a floating [`DragBadge`] entity for a GPUI `.on_drag(...)` callback.
pub fn drag_badge_view(
    label: impl Into<SharedString>,
    p: &Palette,
    cx: &mut App,
) -> Entity<DragBadge> {
    let label = label.into();
    let bg = alpha(p.bg_elevated, 0.94);
    let border = p.accent;
    let text = p.text_primary;
    let accent = p.accent;
    cx.new(move |_| DragBadge {
        label,
        bg,
        border,
        text,
        accent,
    })
}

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
    BuiltinMixRename(OutputBus),
    VstScanPath,
}

/// Normalized slider gesture forwarded to the owning view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SliderInput {
    /// Absolute travel in `[0, 1]` from a click or drag.
    Set(f32),
    /// Shift + Scroll notch: `+1.0` up/right, `-1.0` down/left.
    Step(f32),
    /// Double-click: return to the control's default (unity / center).
    Reset,
}

pub type SliderHandler = Rc<dyn Fn(&mut MixerView, SliderInput, &mut Context<MixerView>)>;
pub type ViewAction = Rc<dyn Fn(&mut MixerView, &mut Context<MixerView>)>;

pub(crate) type PointerDragHandler =
    Rc<dyn Fn(&mut MixerView, Point<Pixels>, &mut Context<MixerView>)>;

/// Outcome of routing a window-level pointer move or release through the active drag slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PointerDragDecision {
    /// Continue dragging: forward the pointer position and stop event propagation.
    Apply,
    /// Left button was released or capture was lost: clear the active drag slot.
    Release,
    /// No active drag or unrelated mouse button: let the event propagate normally.
    Ignore,
}

/// Pure decision rule for window-level `Capture`-phase pointer move events.
pub(crate) const fn classify_pointer_drag_move(
    has_active_drag: bool,
    left_button_held: bool,
) -> PointerDragDecision {
    match (has_active_drag, left_button_held) {
        (true, true) => PointerDragDecision::Apply,
        (true, false) => PointerDragDecision::Release,
        (false, _) => PointerDragDecision::Ignore,
    }
}

/// Pure decision rule for window-level `Capture`-phase mouse-up events.
pub(crate) const fn classify_pointer_drag_up(
    has_active_drag: bool,
    button: MouseButton,
) -> PointerDragDecision {
    if has_active_drag && matches!(button, MouseButton::Left) {
        PointerDragDecision::Release
    } else {
        PointerDragDecision::Ignore
    }
}

/// Captured active pointer drag (sliders, faders, 2D pads, EQ graph, scrollbars) dispatched via
/// `Window::on_mouse_event` in `DispatchPhase::Capture`, so drags never stall when the pointer
/// leaves the control, crosses an `.occlude()` modal backdrop, or leaves the window bounds.
#[derive(Clone)]
pub(crate) struct ActivePointerDrag {
    handler: PointerDragHandler,
}

impl ActivePointerDrag {
    pub(crate) fn new(
        handler: impl Fn(&mut MixerView, Point<Pixels>, &mut Context<MixerView>) + 'static,
    ) -> Self {
        Self {
            handler: Rc::new(handler),
        }
    }

    pub(crate) fn from_slider(
        handler: SliderHandler,
        bounds: Rc<Cell<Bounds<Pixels>>>,
        to_ratio: impl Fn(Bounds<Pixels>, Point<Pixels>) -> Option<f32> + 'static,
    ) -> Self {
        Self::new(move |view, pos, cx| {
            if let Some(r) = to_ratio(bounds.get(), pos) {
                handler(view, SliderInput::Set(r), cx);
            }
        })
    }

    pub(crate) fn apply(
        &self,
        view: &mut MixerView,
        pos: Point<Pixels>,
        cx: &mut Context<MixerView>,
    ) {
        (self.handler)(view, pos, cx);
    }
}

const THUMB: f32 = 16.0;
const TRACK: f32 = 8.0;

/// Pill slider (8px track, accent fill, 16px white thumb). Click, drag, Shift + Scroll, double-click reset.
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

    let b_paint = bounds.clone();

    let track = div()
        .absolute()
        .rounded(px(RADIUS_PILL))
        .bg(p.bg_inset)
        .border_1()
        .border_color(if p.is_dark {
            p.bg_subtle
        } else {
            p.border_default
        })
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
        .border_color(if p.is_dark {
            alpha(p.text_muted, 0.35)
        } else {
            p.border_strong
        })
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

    slider_gestures(outer, handler, bounds, to_ratio, cx).child(inner)
}

/// Studio hardware console fader: recessed track slot, subtle `0 dB` unity reference mark,
/// level fill, and tactile matte fader cap with a sharp center hairline groove.
/// Reuses the exact `slider_gestures` contract (click/drag, Shift+Scroll step, double-click reset).
#[allow(clippy::too_many_arguments)]
pub fn console_fader(
    id: impl Into<ElementId>,
    vertical: bool,
    ratio: f32,
    unity_ratio: f32,
    fill: Hsla,
    notch_color: Hsla,
    p: &Palette,
    cx: &mut Context<MixerView>,
    on_input: impl Fn(&mut MixerView, SliderInput, &mut Context<MixerView>) + 'static,
) -> Stateful<Div> {
    let ratio = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let unity_ratio = if unity_ratio.is_finite() {
        unity_ratio.clamp(0.0, 1.0)
    } else {
        0.8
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

    let b_paint = bounds.clone();
    let rail_w = 5.0_f32;
    let cap_travel = if vertical { 14.0_f32 } else { 12.0_f32 };
    let cap_cross = if vertical { 28.0_f32 } else { 20.0_f32 };

    // Unity (0 dB) tick mark across the fader travel lane
    let unity_tick = if vertical {
        div()
            .absolute()
            .left(px(3.0))
            .right(px(3.0))
            .h(px(1.0))
            .bottom(relative(unity_ratio))
            .bg(p.border_strong)
    } else {
        div()
            .absolute()
            .top(px(3.0))
            .bottom(px(3.0))
            .w(px(1.0))
            .left(relative(unity_ratio))
            .bg(p.border_strong)
    };

    // Recessed fader slot + smooth level fill
    let slot = div()
        .absolute()
        .rounded(px(RADIUS_PILL))
        .bg(if p.is_dark { p.bg_canvas } else { p.bg_inset })
        .border_1()
        .border_color(if p.is_dark {
            p.border_subtle
        } else {
            p.border_default
        })
        .child({
            let f = div().absolute().rounded(px(RADIUS_PILL)).bg(fill);
            if vertical {
                f.bottom_0().left_0().w_full().h(relative(ratio))
            } else {
                f.top_0().left_0().h_full().w(relative(ratio))
            }
        });
    let slot = if vertical {
        slot.top_0()
            .bottom_0()
            .left(relative(0.5))
            .ml(px(-rail_w / 2.0))
            .w(px(rail_w))
    } else {
        slot.left_0()
            .right_0()
            .top(relative(0.5))
            .mt(px(-rail_w / 2.0))
            .h(px(rail_w))
    };

    // Matte hardware fader cap with a crisp 2px center index groove
    let cap_bg = if p.is_dark { p.bg_hover } else { p.white };
    let cap_border = if p.is_dark {
        alpha(p.white, 0.24)
    } else {
        p.border_strong
    };
    let cap = if vertical {
        div()
            .w(px(cap_cross))
            .h(px(cap_travel))
            .flex_none()
            .rounded(px(4.0))
            .bg(cap_bg)
            .border_1()
            .border_color(cap_border)
            .shadow_sm()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(cap_cross - 8.0))
                    .h(px(2.0))
                    .rounded(px(1.0))
                    .bg(notch_color),
            )
    } else {
        div()
            .w(px(cap_travel))
            .h(px(cap_cross))
            .flex_none()
            .rounded(px(4.0))
            .bg(cap_bg)
            .border_1()
            .border_color(cap_border)
            .shadow_sm()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(2.0))
                    .h(px(cap_cross - 6.0))
                    .rounded(px(1.0))
                    .bg(notch_color),
            )
    };

    let anchor = div().absolute().flex().items_center().justify_center();
    let anchor = if vertical {
        anchor.left_0().right_0().h(px(0.0)).bottom(relative(ratio))
    } else {
        anchor.top_0().bottom_0().w(px(0.0)).left(relative(ratio))
    };

    let inner = div()
        .relative()
        .size_full()
        .child(unity_tick)
        .child(slot)
        .child(anchor.child(cap))
        .child(
            canvas(move |b, _, _| b_paint.set(b), |_, _, _, _| {})
                .absolute()
                .size_full(),
        );

    let outer = div().id(id).flex_none().cursor_pointer();
    let outer = if vertical {
        outer.w(px(32.0)).h_full().py(px(cap_travel / 2.0))
    } else {
        outer.h(px(22.0)).w_full().px(px(cap_travel / 2.0))
    };

    slider_gestures(outer, handler, bounds, to_ratio, cx).child(inner)
}

/// Maps a scroll delta to a slider unit step (`±1.0`) only when `Shift` is held.
/// Bare wheel events return `None` so vertical page and popover scrolling is never hijacked.
pub(crate) fn slider_wheel_step(shift: bool, delta_y: f32) -> Option<f32> {
    if !shift || !delta_y.is_finite() || delta_y.abs() <= 0.01 {
        return None;
    }
    Some(delta_y.signum())
}

/// Shared fader gestures: click/drag -> `Set(to_ratio)`, double-click -> `Reset`, Shift + Scroll ->
/// `Step(±1)`. `bounds` is the painted track rect, captured each frame by a `canvas` prepaint.
/// Active drags are tracked at the window capture layer so leaving the slider, crossing an
/// `.occlude()` modal backdrop, or dragging outside the window never stalls the gesture.
pub(crate) fn slider_gestures(
    el: Stateful<Div>,
    handler: SliderHandler,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    to_ratio: impl Fn(Bounds<Pixels>, Point<Pixels>) -> Option<f32> + Clone + 'static,
    cx: &mut Context<MixerView>,
) -> Stateful<Div> {
    let (h_down, b_down, r_down) = (handler.clone(), bounds, to_ratio);
    el.on_mouse_down(
        MouseButton::Left,
        cx.listener(move |view, ev: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            if ev.click_count >= 2 {
                view.active_drag = None;
                h_down(view, SliderInput::Reset, cx);
            } else {
                let drag =
                    ActivePointerDrag::from_slider(h_down.clone(), b_down.clone(), r_down.clone());
                drag.apply(view, ev.position, cx);
                view.active_drag = Some(drag);
            }
        }),
    )
    .on_scroll(cx.listener(move |view, ev: &ScrollEvent, _, cx| {
        if !ev.modifiers.shift {
            return;
        }
        // Windows GPUI translates Shift+WM_MOUSEWHEEL into horizontal `delta.x` (`delta.y == 0`),
        // so fall back to `x` when `y` is zero.
        let d = match ev.delta {
            ScrollDelta::Lines(pt) => {
                if pt.y.abs() > 0.01 {
                    pt.y
                } else {
                    pt.x
                }
            }
            ScrollDelta::Pixels(pt) => {
                let y = pt.y.as_f32() / 24.0;
                if y.abs() > 0.01 {
                    y
                } else {
                    pt.x.as_f32() / 24.0
                }
            }
        };
        if let Some(step) = slider_wheel_step(ev.modifiers.shift, d) {
            cx.stop_propagation();
            handler(view, SliderInput::Step(step), cx);
        }
    }))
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
        .when(!on && !p.is_dark, |d| {
            d.border_1().border_color(p.border_default)
        })
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |view, _, _, cx| on_toggle(view, cx)))
        .child(
            div()
                .size(px(16.0))
                .rounded(px(RADIUS_PILL))
                .bg(p.white)
                .when(!p.is_dark, |d| {
                    d.border_1().border_color(alpha(p.text_primary, 0.25))
                })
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
        .border_color(p.border_subtle);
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
                    d.bg(alpha(p.accent, 0.22))
                        .border_color(alpha(p.accent, 0.55))
                })
                .when(!active, |d| {
                    d.border_color(gpui::transparent_black())
                        .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                })
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |view, _, _, cx| action(view, cx)))
                .child(label),
        );
    }
    row
}

/// 28×28 borderless icon button with a single hover plate (never chain another `.hover()`).
fn icon_button_with_hover(
    id: impl Into<ElementId>,
    data: IconName,
    tint: Hsla,
    hover_bg: Hsla,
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
        .hover(move |s| s.bg(hover_bg))
        .child(icon(data, 16.0, tint))
}

/// 28×28 borderless icon button without a pre-attached `on_mouse_down` (for `popover_opener`).
pub fn icon_button_raw(
    id: impl Into<ElementId>,
    data: IconName,
    tint: Hsla,
    p: &Palette,
) -> Stateful<Div> {
    icon_button_with_hover(id, data, tint, p.bg_hover)
}

/// 28×28 borderless icon button with a hover plate; callers attach `on_click`.
pub fn icon_button(
    id: impl Into<ElementId>,
    data: IconName,
    tint: Hsla,
    p: &Palette,
) -> Stateful<Div> {
    icon_button_raw(id, data, tint, p)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// 28×28 destructive icon button with a danger-tinted hover plate; callers attach `on_click`.
pub fn danger_icon_button(
    id: impl Into<ElementId>,
    data: IconName,
    tint: Hsla,
    p: &Palette,
) -> Stateful<Div> {
    icon_button_with_hover(id, data, tint, alpha(p.danger, 0.14))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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

/// Bordered 28px control-radius button without a pre-attached `on_mouse_down` (for `popover_opener`).
pub fn button_raw(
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
        .when_some(leading, |d, data| {
            d.child(icon(data, 16.0, p.text_secondary))
        })
        .child(label.into())
}

/// Bordered 28px control-radius button with an optional leading icon; callers attach handlers.
pub fn button(
    id: impl Into<ElementId>,
    leading: Option<IconName>,
    label: impl Into<SharedString>,
    p: &Palette,
) -> Stateful<Div> {
    button_raw(id, leading, label, p)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
            cx.listener(move |view, _, window, cx| {
                cx.stop_propagation();
                window.focus(&view.focus_handle, cx);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_wheel_step_requires_shift_and_ignores_trivial_or_non_finite_deltas() {
        for delta in [
            -10.0,
            -1.0,
            -0.02,
            0.0,
            0.02,
            1.0,
            10.0,
            f32::NAN,
            f32::INFINITY,
        ] {
            assert_eq!(slider_wheel_step(false, delta), None, "delta={delta}");
        }
        assert_eq!(slider_wheel_step(true, 0.0), None);
        assert_eq!(slider_wheel_step(true, 0.01), None);
        assert_eq!(slider_wheel_step(true, -0.01), None);
        assert_eq!(slider_wheel_step(true, f32::NAN), None);
        assert_eq!(slider_wheel_step(true, f32::INFINITY), None);
        assert_eq!(slider_wheel_step(true, 0.02), Some(1.0));
        assert_eq!(slider_wheel_step(true, 3.0), Some(1.0));
        assert_eq!(slider_wheel_step(true, -0.02), Some(-1.0));
        assert_eq!(slider_wheel_step(true, -3.0), Some(-1.0));
    }

    #[test]
    fn pointer_drag_capture_tracks_outside_hover_and_releases_cleanly() {
        // Active drag with left button held always applies regardless of hover/occlusion/bounds.
        assert_eq!(
            classify_pointer_drag_move(true, true),
            PointerDragDecision::Apply
        );
        // If button is no longer held (e.g. lost focus / capture), release the stuck drag.
        assert_eq!(
            classify_pointer_drag_move(true, false),
            PointerDragDecision::Release
        );
        // Without an active drag, moving with left button held must never drive-by scrub a slider.
        assert_eq!(
            classify_pointer_drag_move(false, true),
            PointerDragDecision::Ignore
        );
        assert_eq!(
            classify_pointer_drag_move(false, false),
            PointerDragDecision::Ignore
        );

        // Only Left mouse-up ends an active drag; secondary buttons do not cancel it.
        assert_eq!(
            classify_pointer_drag_up(true, MouseButton::Left),
            PointerDragDecision::Release
        );
        assert_eq!(
            classify_pointer_drag_up(true, MouseButton::Right),
            PointerDragDecision::Ignore
        );
        assert_eq!(
            classify_pointer_drag_up(true, MouseButton::Middle),
            PointerDragDecision::Ignore
        );
        assert_eq!(
            classify_pointer_drag_up(false, MouseButton::Left),
            PointerDragDecision::Ignore
        );
    }
}
