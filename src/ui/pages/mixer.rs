//! Mixer page: two distinct studio looks — Wave Link (Matrix routing grid) and Console
//! (tactile Voicemeeter-inspired strips with a Vertical/Horizontal orientation toggle,
//! right-side Master Bus Rack in Vertical, and slim bottom Master Bar in Horizontal).

use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, IntoElement, MouseButton,
    ScrollEvent, Window,
};

use crate::domain::models::ChannelState;
use crate::system::settings::MixerLayout;
use crate::ui::components::controls::{button, button_raw, icon_button};
use crate::ui::design::icons::{
    icon, AUDIOPHILE_WAVE, CHEVRON_LEFT, CHEVRON_RIGHT, EYE, LAYOUT_HORIZONTAL, LAYOUT_MATRIX,
    LAYOUT_VERTICAL, MIXER, PLUS,
};
use crate::ui::design::theme::alpha;
use crate::ui::design::tokens::{
    CARD_WIDTH_PRO_PX, CARD_WIDTH_SIMPLE_PX, RADIUS_CONTROL, RADIUS_PILL,
};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE};
use crate::ui::overlays::popovers::PopoverKind;
use crate::ui::state::{shift_scroll_x, MixerView};

const DECK_GAP_PX: f32 = 8.0;
const DECK_PAD_X_PX: f32 = 32.0;
const RACK_GAP_PX: f32 = 10.0;
const VERTICAL_STRIP_MAX_PX: f32 = 216.0;
const RACK_STRIP_W_PX: f32 = 102.0;
const RACK_STRIP_GAP_PX: f32 = 6.0;
const RACK_PAD_X_PX: f32 = 16.0;
const RACK_MIN_W_PX: f32 = 248.0;
const RACK_MAX_W_PX: f32 = 420.0;

/// Computes the right-side Master Bus Rack width in Vertical Console mode so 2–3 mixes fit
/// without horizontal scrolling while 4+ mixes scroll cleanly inside a bounded rack.
pub(crate) fn vertical_master_rack_width(
    viewport_width_px: f32,
    sidebar_width_px: f32,
    visible_mix_count: usize,
) -> f32 {
    let mixes = visible_mix_count.max(1);
    let ideal = mixes as f32 * RACK_STRIP_W_PX
        + mixes.saturating_sub(1) as f32 * RACK_STRIP_GAP_PX
        + RACK_PAD_X_PX;
    let avail = if viewport_width_px.is_finite() && sidebar_width_px.is_finite() {
        (viewport_width_px - sidebar_width_px - DECK_PAD_X_PX).max(RACK_MIN_W_PX)
    } else {
        1180.0
    };
    let cap = (avail * 0.36).clamp(RACK_MIN_W_PX, RACK_MAX_W_PX);
    ideal.clamp(RACK_MIN_W_PX, cap).floor()
}

/// Responsive width for Vertical Console channel strips: stretches cleanly across available
/// workspace (after reserving the right Master Rack) up to `216px` and floors at `base_w`
/// so narrow windows scroll smoothly.
pub(crate) fn vertical_card_width(
    viewport_width_px: f32,
    sidebar_width_px: f32,
    reserved_right_px: f32,
    visible_count: usize,
    base_w: f32,
) -> f32 {
    if !viewport_width_px.is_finite()
        || !sidebar_width_px.is_finite()
        || !reserved_right_px.is_finite()
    {
        return base_w;
    }
    let count = visible_count.max(1);
    let avail_w =
        (viewport_width_px - sidebar_width_px - DECK_PAD_X_PX - reserved_right_px).max(0.0);
    let gaps = count.saturating_sub(1) as f32 * DECK_GAP_PX;
    (((avail_w - gaps) / count as f32).floor())
        .max(base_w)
        .min(VERTICAL_STRIP_MAX_PX)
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

    /// Two-option studio look switcher (`Wave Link | Console`) plus a contextual
    /// `Vertical | Horizontal` orientation toggle whenever `Console` is active.
    pub(crate) fn render_layout_switcher(
        &self,
        layout: MixerLayout,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette();
        let is_matrix = layout == MixerLayout::Matrix;
        let is_console = !is_matrix;

        let make_tab =
            |id: String, glyph: gpui::assets::IconName, label: &'static str, active: bool| {
                div()
                    .id(ElementId::Name(id.into()))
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
                    .child(icon(
                        glyph,
                        14.0,
                        if active { p.text_accent } else { p.text_muted },
                    ))
                    .child(label)
            };

        let look_pill = div()
            .flex()
            .items_center()
            .p(px(3.0))
            .gap(px(2.0))
            .rounded(px(RADIUS_CONTROL + 2.0))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_subtle)
            .child(
                make_tab(
                    "mix-look-wavelink".into(),
                    LAYOUT_MATRIX,
                    "Wave Link",
                    is_matrix,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.set_mixer_layout(MixerLayout::Matrix, cx);
                })),
            )
            .child(
                make_tab("mix-look-console".into(), MIXER, "Console", is_console).on_click(
                    cx.listener(|view, _, _, cx| {
                        let target = view.settings.last_console_layout();
                        view.set_mixer_layout(target, cx);
                    }),
                ),
            );

        let orient_pill = is_console.then(|| {
            div()
                .flex()
                .items_center()
                .p(px(3.0))
                .gap(px(2.0))
                .rounded(px(RADIUS_CONTROL + 2.0))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .child(
                    make_tab(
                        "mix-orient-vertical".into(),
                        LAYOUT_VERTICAL,
                        "Vertical",
                        layout == MixerLayout::Vertical,
                    )
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.set_mixer_layout(MixerLayout::Vertical, cx);
                    })),
                )
                .child(
                    make_tab(
                        "mix-orient-horizontal".into(),
                        LAYOUT_HORIZONTAL,
                        "Horizontal",
                        layout == MixerLayout::Horizontal,
                    )
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.set_mixer_layout(MixerLayout::Horizontal, cx);
                    })),
                )
        });

        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(look_pill)
            .children(orient_pill)
    }

    pub(crate) fn render_mixer_page(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let layout = self.settings.effective_mixer_layout();
        if layout == MixerLayout::Matrix {
            return self.render_matrix_page(window, cx);
        }
        let p = self.palette();
        let horizontal = layout == MixerLayout::Horizontal;
        let visible: Vec<&ChannelState> =
            self.state.channels.iter().filter(|c| !c.hidden).collect();
        let visible_mixes = self.state.ordered_visible_mix_columns();

        let viewport_w = f32::from(window.viewport_size().width);
        let sidebar_w = self.sidebar_width(window);
        let rack_w = vertical_master_rack_width(viewport_w, sidebar_w, visible_mixes.len());
        let reserved_right = rack_w + RACK_GAP_PX;
        let base_card_w = if self.is_pro() {
            CARD_WIDTH_PRO_PX
        } else {
            CARD_WIDTH_SIMPLE_PX
        };
        let card_w = vertical_card_width(
            viewport_w,
            sidebar_w,
            reserved_right,
            visible.len(),
            base_card_w,
        );
        let avail_strips_w = (viewport_w - sidebar_w - DECK_PAD_X_PX - reserved_right).max(0.0);
        let total_cards_w =
            visible.len() as f32 * card_w + visible.len().saturating_sub(1) as f32 * DECK_GAP_PX;

        let layout_toggle = self.render_layout_switcher(layout, cx);

        let show_deck_scroll_btns = !horizontal && total_cards_w > avail_strips_w + 1.0;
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
                    .size(px(28.0))
                    .bg(p.bg_surface)
                    .border_1()
                    .border_color(p.border_subtle)
                    .when(at_start, |d| d.opacity(0.5))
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
                    .size(px(28.0))
                    .bg(p.bg_surface)
                    .border_1()
                    .border_color(p.border_subtle)
                    .when(at_end, |d| d.opacity(0.5))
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
            .pt(px(12.0))
            .pb(px(4.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_size(px(TEXT_PAGE_TITLE))
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_primary)
                            .child("Mixer"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_muted)
                            .child(format!(
                                "{} inputs · {} mixes",
                                visible.len(),
                                visible_mixes.len()
                            )),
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
                    }),
            )
            .child(header_controls);

        if horizontal {
            let deck = if visible.is_empty() {
                self.render_empty_deck(cx).into_any_element()
            } else {
                let mut list = div()
                    .w_full()
                    .max_w(px(1240.0))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap(px(6.0));
                for ch in &visible {
                    list = list.child(self.render_horizontal_channel_card(ch, &visible_mixes, cx));
                }
                div()
                    .id("channel-deck-h")
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .overflow_y_scroll()
                    .px(px(16.0))
                    .py(px(10.0))
                    .child(list)
                    .into_any_element()
            };

            return div()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex()
                .flex_col()
                .child(mixer_header)
                .child(deck)
                .child(self.render_dock(cx));
        }

        // Vertical Console: Input Strips (left) + Dedicated Master Bus Rack (right), full height.
        let inputs_area = if visible.is_empty() {
            self.render_empty_deck(cx).into_any_element()
        } else {
            let mut inner = div()
                .flex_none()
                .h_full()
                .flex()
                .flex_row()
                .items_stretch()
                .justify_start()
                .gap(px(DECK_GAP_PX));
            for ch in &visible {
                inner = inner.child(self.render_channel_card(ch, card_w, &visible_mixes, cx));
            }
            let deck_scroll = self.channel_deck_scroll.clone();
            div()
                .id("channel-deck")
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .flex()
                .flex_row()
                .items_stretch()
                .overflow_x_scroll()
                .track_scroll(&self.channel_deck_scroll)
                .on_scroll(cx.listener(move |_, _ev: &ScrollEvent, _, cx| {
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

        let master_rack = self.render_vertical_master_rack(&visible_mixes, rack_w, cx);

        div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_col()
            .child(mixer_header)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .px(px(16.0))
                    .pt(px(8.0))
                    .pb(px(14.0))
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(RACK_GAP_PX))
                    .child(inputs_area)
                    .child(master_rack),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::design::tokens::{SIDEBAR_COLLAPSED_PX, SIDEBAR_WIDTH_PX};

    #[test]
    fn vertical_console_geometry_fits_inputs_and_master_rack_cleanly() {
        // 1280px compact window (56px sidebar), 3 mixes -> Master Rack fits 3x102px strips (334px).
        let rack_3 = vertical_master_rack_width(1280.0, SIDEBAR_COLLAPSED_PX, 3);
        assert_eq!(rack_3, 334.0);
        // 5 input strips fit inside the remaining width with zero horizontal overflow at 1280px.
        let strip_5 = vertical_card_width(
            1280.0,
            SIDEBAR_COLLAPSED_PX,
            rack_3 + RACK_GAP_PX,
            5,
            CARD_WIDTH_SIMPLE_PX,
        );
        assert!(strip_5 >= CARD_WIDTH_SIMPLE_PX);
        assert!(strip_5 <= VERTICAL_STRIP_MAX_PX);

        // 2560px ultrawide -> strip caps cleanly at VERTICAL_STRIP_MAX_PX so strips stay sleek.
        assert_eq!(
            vertical_card_width(
                2560.0,
                SIDEBAR_WIDTH_PX,
                334.0 + RACK_GAP_PX,
                5,
                CARD_WIDTH_SIMPLE_PX
            ),
            VERTICAL_STRIP_MAX_PX
        );

        // NaN guard falls back to base_w cleanly.
        assert_eq!(
            vertical_card_width(f32::NAN, SIDEBAR_COLLAPSED_PX, 334.0, 5, CARD_WIDTH_PRO_PX),
            CARD_WIDTH_PRO_PX
        );
    }
}
