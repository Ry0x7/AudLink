//! Root studio shell: titlebar + sidebar + active page, overlays, toasts, and Mini Mode.

pub mod master_dock;
pub mod sidebar;
pub mod studio_dock;
pub mod titlebar;

use std::time::Duration;

use gpui::{
    div, ease_out_quint, prelude::*, px, Animation, AnimationExt, Context, ElementId, IntoElement,
    KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent, Render, Stateful, Window,
};

use crate::ui::components::controls::SliderInput;
use crate::ui::design::tokens::studio;
use crate::ui::design::typography::TEXT_CONTROL;
use crate::ui::model::NavPage;
use crate::ui::state::MixerView;

fn attach_slider_drag_capture(
    el: Stateful<gpui::Div>,
    cx: &mut Context<MixerView>,
) -> Stateful<gpui::Div> {
    el.on_mouse_move(cx.listener(|view, ev: &MouseMoveEvent, _, cx| {
        if ev.dragging() {
            if let Some(drag) = view.active_slider.clone() {
                if let Some(r) = (drag.to_ratio)(drag.bounds.get(), ev.position) {
                    (drag.handler)(view, SliderInput::Set(r), cx);
                }
            }
        } else if view.active_slider.is_some() {
            view.active_slider = None;
        }
    }))
    .on_mouse_up(
        MouseButton::Left,
        cx.listener(|view, _: &MouseUpEvent, _, _| {
            view.active_slider = None;
        }),
    )
}

impl Render for MixerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let toasts = self.render_toasts(cx);

        if self.mini_mode {
            return attach_slider_drag_capture(
                div()
                    .id("audtato-mini-root")
                    .track_focus(&self.focus_handle)
                    .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                        view.handle_key_down(event, cx);
                    })),
                cx,
            )
            .relative()
            .size_full()
            .bg(p.bg_canvas)
            .text_color(p.text_primary)
            .font_family(studio().typography.font_family.as_str())
            .text_size(px(TEXT_CONTROL))
            .child(self.render_mini_mode(window, cx))
            .when_some(toasts, |d, el| d.child(gpui::deferred(el).with_priority(4)));
        }

        let page_inner = match self.active_page {
            NavPage::Mixer => self.render_mixer_page(window, cx).into_any_element(),
            NavPage::Soundboard => self.render_soundboard_page(cx).into_any_element(),
            NavPage::Recorder => self.render_recorder_page(cx).into_any_element(),
            NavPage::Effects => self.render_effects_page(cx).into_any_element(),
            NavPage::Routing => self.render_routing_page(cx).into_any_element(),
            NavPage::Settings => self.render_settings_page(cx).into_any_element(),
        };
        let page_content = div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .child(page_inner)
            .with_animation(
                ElementId::Name(format!("page-enter-{}", self.page_nonce).into()),
                Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()),
                |el, delta| el.opacity(0.35 + 0.65 * delta),
            );

        let popover = self.render_popover_layer(window, cx);
        let support_banner = self.render_support_banner(cx);
        let fx_sheet = self.render_fx_sheet(cx);
        let apps_modal = self.render_apps_modal(cx);
        let onboarding = self.render_onboarding(cx);
        let help = self.render_help_overlay(cx);

        attach_slider_drag_capture(
            div()
                .id("audtato-root")
                .track_focus(&self.focus_handle)
                .on_key_down(cx.listener(|view, event: &KeyDownEvent, _, cx| {
                    view.handle_key_down(event, cx);
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, window, cx| {
                        window.focus(&view.focus_handle, cx);
                        view.blur_text_field(cx);
                    }),
                ),
            cx,
        )
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .bg(p.bg_canvas)
        .text_color(p.text_primary)
        .font_family(studio().typography.font_family.as_str())
        .text_size(px(TEXT_CONTROL))
        .child(self.render_titlebar(window, cx))
        .child(
            div()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex()
                .flex_row()
                .child(self.render_sidebar(window, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .flex()
                        .flex_col()
                        .child(page_content),
                ),
        )
        .when_some(support_banner, |d, el| {
            d.child(gpui::deferred(el).with_priority(1))
        })
        .when_some(popover, |d, el| {
            d.child(gpui::deferred(el).with_priority(2))
        })
        .when_some(fx_sheet, |d, el| {
            d.child(gpui::deferred(el).with_priority(3))
        })
        .when_some(apps_modal, |d, el| {
            d.child(gpui::deferred(el).with_priority(3))
        })
        .when_some(onboarding, |d, el| {
            d.child(gpui::deferred(el).with_priority(3))
        })
        .when_some(help, |d, el| d.child(gpui::deferred(el).with_priority(3)))
        .when_some(toasts, |d, el| d.child(gpui::deferred(el).with_priority(4)))
    }
}
