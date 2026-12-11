//! Mixer page: Wave Link-style matrix (default) or channel deck (vertical / horizontal),
//! mixer header, layout switcher, and empty state.

use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, IntoElement, MouseButton,
    ScrollEvent, Window,
};

use crate::domain::models::ChannelState;
use crate::system::settings::MixerLayout;
use crate::ui::components::controls::{button, button_raw, icon_button};
use crate::ui::design::icons::{
    icon, AUDIOPHILE_WAVE, CHEVRON_LEFT, CHEVRON_RIGHT, EYE, LAYOUT_HORIZONTAL, LAYOUT_MATRIX,
    LAYOUT_VERTICAL, PLUS,
};
use crate::ui::design::theme::alpha;
use crate::ui::design::tokens::{
    CARD_WIDTH_PRO_PX, CARD_WIDTH_SIMPLE_PX, RADIUS_CONTROL, RADIUS_PILL,
};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE};
use crate::ui::overlays::popovers::PopoverKind;
use crate::ui::state::{shift_scroll_x, MixerView};

const DECK_GAP_PX: f32 = 12.0;
const DECK_PAD_X_PX: f32 = 32.0;
const VERTICAL_CARD_MAX_PX: f32 = 300.0;

/// Responsive width for Vertical channel cards: stretches across wide viewports up to `300px`
/// and floors at `base_w` (`224px` Simple / `248px` Pro) so narrow windows scroll cleanly.
pub(crate) fn vertical_card_width(
    viewport_width_px: f32,
    sidebar_width_px: f32,
    visible_count: usize,
    base_w: f32,
) -> f32 {
    if !viewport_width_px.is_finite() || !sidebar_width_px.is_finite() {
        return base_w;
    }
    let count = visible_count.max(1);
    let avail_w = (viewport_width_px - sidebar_width_px - DECK_PAD_X_PX).max(0.0);
    let gaps = count.saturating_sub(1) as f32 * DECK_GAP_PX;
    (((avail_w - gaps) / count as f32).floor())
        .max(base_w)
        .min(VERTICAL_CARD_MAX_PX)
}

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
                        button_raw("empty-add", Some(PLUS), "Add Channel", &p),
                        PopoverKind::Add,
                        cx,
                    )),
            )
    }

    /// Borderless `Matrix | Vertical | Horizontal` switcher shared by every mixer layout.
    pub(crate) fn render_layout_switcher(
        &self,
        layout: MixerLayout,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette();
        let mut row = div()
            .flex()
            .items_center()
            .p(px(3.0))
            .gap(px(2.0))
            .rounded(px(RADIUS_CONTROL + 2.0))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_subtle);
        for (option, glyph, label) in [
            (MixerLayout::Matrix, LAYOUT_MATRIX, "Matrix"),
            (MixerLayout::Vertical, LAYOUT_VERTICAL, "Vertical"),
            (MixerLayout::Horizontal, LAYOUT_HORIZONTAL, "Horizontal"),
        ] {
            let active = option == layout;
            row = row.child(
                div()
                    .id(ElementId::Name(format!("mix-layout-{label}").into()))
                    .h(px(28.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(RADIUS_CONTROL))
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
                    .when(active, |d| d.bg(p.bg_elevated))
                    .when(!active, |d| d.hover(|s| s.text_color(p.text_primary)))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| view.set_mixer_layout(option, cx)))
                    .child(icon(
                        glyph,
                        14.0,
                        if active { p.text_accent } else { p.text_muted },
                    ))
                    .child(label),
            );
        }
        row
    }

    pub(crate) fn render_mixer_page(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let layout = self.settings.effective_mixer_layout();
        if layout == MixerLayout::Matrix {
            return self.render_matrix_page(window, cx);
        }
        let p = self.palette();
        let horizontal = layout == MixerLayout::Horizontal;
        let visible: Vec<ChannelState> = self
            .state
            .channels
            .iter()
            .filter(|c| !c.hidden)
            .cloned()
            .collect();

        let viewport_w = f32::from(window.viewport_size().width);
        let sidebar_w = self.sidebar_width(window);
        let base_card_w = if self.is_pro() || self.is_voicemeeter() {
            CARD_WIDTH_PRO_PX
        } else {
            CARD_WIDTH_SIMPLE_PX
        };
        let card_w = vertical_card_width(viewport_w, sidebar_w, visible.len(), base_card_w);
        let avail_w = (viewport_w - sidebar_w - DECK_PAD_X_PX).max(0.0);
        let total_cards_w =
            visible.len() as f32 * card_w + visible.len().saturating_sub(1) as f32 * DECK_GAP_PX;

        let layout_toggle = self.render_layout_switcher(layout, cx);

        let show_deck_scroll_btns = !horizontal && total_cards_w > avail_w + 1.0;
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
                    .bg(p.bg_surface)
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
                    .bg(p.bg_surface)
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
                inner = inner.child(self.render_channel_card(ch, card_w, cx));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::design::tokens::{SIDEBAR_COLLAPSED_PX, SIDEBAR_WIDTH_PX};

    #[test]
    fn vertical_cards_scale_when_maximized_and_floor_or_cap_cleanly() {
        // 1920px maximized (224px sidebar), 6 channels -> scales smoothly from 224px to 267px.
        assert_eq!(
            vertical_card_width(1920.0, SIDEBAR_WIDTH_PX, 6, CARD_WIDTH_SIMPLE_PX),
            267.0
        );
        // 2560px ultrawide, 6 channels -> caps cleanly at 300px.
        assert_eq!(
            vertical_card_width(2560.0, SIDEBAR_WIDTH_PX, 6, CARD_WIDTH_SIMPLE_PX),
            VERTICAL_CARD_MAX_PX
        );
        // 1280px compact (56px sidebar), 6 channels -> floors at base_w so horizontal scroll engages.
        assert_eq!(
            vertical_card_width(1280.0, SIDEBAR_COLLAPSED_PX, 6, CARD_WIDTH_SIMPLE_PX),
            CARD_WIDTH_SIMPLE_PX
        );
        assert_eq!(
            vertical_card_width(1280.0, SIDEBAR_COLLAPSED_PX, 6, CARD_WIDTH_PRO_PX),
            CARD_WIDTH_PRO_PX
        );
        assert_eq!(
            vertical_card_width(f32::NAN, SIDEBAR_COLLAPSED_PX, 6, CARD_WIDTH_SIMPLE_PX),
            CARD_WIDTH_SIMPLE_PX
        );
    }
}
