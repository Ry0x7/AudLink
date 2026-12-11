//! Mixer page: channel deck (vertical / horizontal), mixer header, and empty state.

use gpui::assets::IconName;
use gpui::{div, prelude::*, px, Context, Div, FontWeight, IntoElement, MouseButton, ScrollEvent};

use crate::domain::models::ChannelState;
use crate::ui::components::controls::{button, icon_button};
use crate::ui::design::icons::{
    icon, AUDIOPHILE_WAVE, CHEVRON_LEFT, CHEVRON_RIGHT, EYE, LAYOUT_HORIZONTAL, LAYOUT_VERTICAL,
    PLUS,
};
use crate::ui::design::theme::alpha;
use crate::ui::design::tokens::{RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE};
use crate::ui::overlays::popovers::PopoverKind;
use crate::ui::state::{shift_scroll_x, MixerView};

impl MixerView {
    pub(crate) fn render_empty_deck(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let hidden = self.hidden_count();
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .child(
                div()
                    .text_size(px(TEXT_PAGE_TITLE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("No channels shown"),
            )
            .child(
                div()
                    .text_size(px(TEXT_CONTROL))
                    .text_color(p.text_secondary)
                    .child("Add a running app, audio device, or restore the studio layout."),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        button("empty-reset", None, "Restore Defaults", &p)
                            .on_click(cx.listener(|view, _, _, cx| view.reset_studio(cx))),
                    )
                    .when(hidden > 0, |d| {
                        d.child(
                            button("empty-show", Some(EYE), "Show Hidden", &p)
                                .on_click(cx.listener(|view, _, _, cx| view.show_all_hidden(cx))),
                        )
                    })
                    .child(Self::popover_opener(
                        button("empty-add", Some(PLUS), "Add Channel", &p),
                        PopoverKind::Add,
                        cx,
                    )),
            )
    }

    pub(crate) fn render_mixer_page(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let horizontal = self.settings.horizontal_mixer;
        let visible: Vec<ChannelState> = self
            .state
            .channels
            .iter()
            .filter(|c| !c.hidden)
            .cloned()
            .collect();

        // Compact mixer header bar: channel count + active mode badges + Vertical | Horizontal toggle
        let layout_btn = |id: &'static str, glyph: IconName, label: &'static str, active: bool| {
            div()
                .id(id)
                .h(px(24.0))
                .px(px(9.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .rounded(px(RADIUS_CONTROL - 1.0))
                .border_1()
                .text_size(px(TEXT_CAPTION))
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
                .child(icon(
                    glyph,
                    13.0,
                    if active { p.accent } else { p.text_muted },
                ))
                .child(label)
        };

        let layout_toggle = div()
            .flex()
            .items_center()
            .p(px(2.0))
            .gap(px(2.0))
            .rounded(px(RADIUS_CONTROL + 1.0))
            .bg(p.bg_inset)
            .border_1()
            .border_color(p.bg_subtle)
            .child(
                layout_btn("mix-layout-v", LAYOUT_VERTICAL, "Vertical", !horizontal)
                    .on_click(cx.listener(|view, _, _, cx| view.set_horizontal_mixer(false, cx))),
            )
            .child(
                layout_btn("mix-layout-h", LAYOUT_HORIZONTAL, "Horizontal", horizontal)
                    .on_click(cx.listener(|view, _, _, cx| view.set_horizontal_mixer(true, cx))),
            );

        let show_deck_scroll_btns = !horizontal && visible.len() > 4;
        let scroll_btns = show_deck_scroll_btns.then(|| {
            let offset_x = f32::from(self.channel_deck_scroll.offset().x);
            let max_x = f32::from(self.channel_deck_scroll.max_offset().x).max(0.0);
            let at_start = offset_x >= -1.0;
            let at_end = max_x > 0.5 && offset_x <= -max_x + 1.0;

            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    icon_button(
                        "deck-scroll-left",
                        CHEVRON_LEFT,
                        if at_start {
                            p.text_muted
                        } else {
                            p.text_secondary
                        },
                        &p,
                    )
                    .size(px(26.0))
                    .bg(p.bg_inset)
                    .border_1()
                    .border_color(p.bg_subtle)
                    .when(at_start, |d| d.opacity(0.55))
                    .on_click(cx.listener(|view, _, _, cx| {
                        shift_scroll_x(&view.channel_deck_scroll, 220.0);
                        cx.notify();
                    })),
                )
                .child(
                    icon_button(
                        "deck-scroll-right",
                        CHEVRON_RIGHT,
                        if at_end {
                            p.text_muted
                        } else {
                            p.text_secondary
                        },
                        &p,
                    )
                    .size(px(26.0))
                    .bg(p.bg_inset)
                    .border_1()
                    .border_color(p.bg_subtle)
                    .when(at_end, |d| d.opacity(0.55))
                    .on_click(cx.listener(|view, _, _, cx| {
                        shift_scroll_x(&view.channel_deck_scroll, -220.0);
                        cx.notify();
                    })),
                )
        });

        let header_controls = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .children(scroll_btns)
            .child(layout_toggle);

        let mixer_header = div()
            .flex_none()
            .w_full()
            .px(px(16.0))
            .pt(px(10.0))
            .pb(px(2.0))
            .flex()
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
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_secondary)
                            .child(format!("{} Channels", visible.len())),
                    )
                    .when(self.settings.audiophile_mode, |d| {
                        d.child(
                            div()
                                .h(px(20.0))
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .rounded(px(RADIUS_PILL))
                                .bg(alpha(p.success, 0.14))
                                .border_1()
                                .border_color(alpha(p.success, 0.35))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.success)
                                .child(icon(AUDIOPHILE_WAVE, 11.0, p.success))
                                .child("Audiophile"),
                        )
                    })
                    .when(self.settings.voicemeeter_mode, |d| {
                        d.child(
                            div()
                                .h(px(20.0))
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .rounded(px(RADIUS_PILL))
                                .bg(alpha(p.warn, 0.14))
                                .border_1()
                                .border_color(alpha(p.warn, 0.35))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.warn)
                                .child("Voicemeeter A1–B2"),
                        )
                    }),
            )
            .child(header_controls);

        let deck = if visible.is_empty() {
            self.render_empty_deck(cx).into_any_element()
        } else if horizontal {
            let mut list = div()
                .w_full()
                .max_w(px(1120.0))
                .mx_auto()
                .flex()
                .flex_col()
                .gap(px(8.0));
            for ch in &visible {
                list = list.child(self.render_horizontal_channel_card(ch, cx));
            }
            div()
                .id("channel-deck-h")
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .overflow_y_scroll()
                .px(px(16.0))
                .py(px(12.0))
                .child(list)
                .into_any_element()
        } else {
            let mut inner = div()
                .flex_none()
                .h_full()
                .flex()
                .flex_row()
                .items_stretch()
                .justify_start()
                .gap(px(12.0))
                .px(px(16.0));
            for ch in &visible {
                inner = inner.child(self.render_channel_card(ch, cx));
            }
            let deck_scroll = self.channel_deck_scroll.clone();
            div()
                .id("channel-deck")
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex()
                .flex_row()
                .items_stretch()
                .py(px(12.0))
                .overflow_x_scroll()
                .track_scroll(&self.channel_deck_scroll)
                .on_scroll(cx.listener(move |_, _ev: &ScrollEvent, _, cx| {
                    // GPUI's built-in scroll listener translates both horizontal trackpad `delta.x`
                    // and vertical mousewheel `delta.y` into `offset.x` on an `overflow_x_scroll`
                    // container; clamp cleanly to `[-max_offset.x, 0.0]` and stop propagation.
                    let max_x = f32::from(deck_scroll.max_offset().x).max(0.0);
                    if max_x > 0.5 {
                        shift_scroll_x(&deck_scroll, 0.0);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(inner)
                .into_any_element()
        };

        div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .child(mixer_header)
            .child(deck)
            .child(self.render_dock(cx))
    }
}
