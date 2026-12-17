//! Slim studio rail (`56px` icons / `224px` labeled) with 6 studio pages and quick Profile,
//! Setup Wizard, and Help access at the bottom. Active row = borderless `bg_active` tile.

use gpui::assets::IconName;
use gpui::{
    div, prelude::*, px, AnyElement, Context, Div, ElementId, FontWeight, MouseButton,
    SharedString, Stateful, Window,
};

use crate::ui::design::icons::{
    icon, CHEVRON_DOWN, EQ_BANDS, GEAR, HEART, HELP_CIRCLE, MIXER, PAD_GRID, ROUTING, SLIDERS,
    SPARKLES, TAPE_REEL,
};
use crate::ui::design::theme::Palette;
use crate::ui::design::tokens::{NAV_ROW_PX, RADIUS_CONTROL, RADIUS_PILL, SPACE_2, SPACE_3};
use crate::ui::design::typography::{MONO_FONT_FAMILY, TEXT_BODY, TEXT_CAPTION};
use crate::ui::model::NavPage;
use crate::ui::overlays::popovers::PopoverKind;
use crate::ui::state::MixerView;

/// Vertical rhythm between rail tiles.
const RAIL_GAP_PX: f32 = 8.0;

pub(crate) const fn nav_icon(page: NavPage) -> IconName {
    match page {
        NavPage::Mixer => MIXER,
        NavPage::Soundboard => PAD_GRID,
        NavPage::Recorder => TAPE_REEL,
        NavPage::Effects => EQ_BANDS,
        NavPage::Routing => ROUTING,
        NavPage::Settings => GEAR,
    }
}

/// Borderless rail tile: icon-only (centered) when collapsed, icon + label when expanded.
fn rail_tile(
    id: impl Into<ElementId>,
    leading: AnyElement,
    label: impl Into<SharedString>,
    collapsed: bool,
    p: &Palette,
) -> Stateful<Div> {
    div()
        .id(id)
        .w_full()
        .h(px(NAV_ROW_PX))
        .px(px(if collapsed { 0.0 } else { SPACE_3 }))
        .flex()
        .items_center()
        .when(collapsed, |d| d.justify_center())
        .gap(px(SPACE_3))
        .rounded(px(RADIUS_CONTROL))
        .text_color(p.text_secondary)
        .cursor_pointer()
        .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
        .child(leading)
        .when(!collapsed, |d| {
            d.child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(TEXT_BODY))
                    .font_weight(FontWeight::MEDIUM)
                    .child(label.into()),
            )
        })
}

impl MixerView {
    pub(crate) fn render_sidebar(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let collapsed = self.is_sidebar_collapsed(window);
        let width = self.sidebar_width(window);

        let mut nav_col = div().flex().flex_col().gap(px(RAIL_GAP_PX));
        for page in NavPage::ALL {
            nav_col = nav_col.child(self.render_nav_row(page, collapsed, &p, cx));
        }

        // Treat empty or legacy auto-stamped "Voicemeeter Potato" profile labels as default
        // so the sidebar Profile menu never masquerades as a duplicate workspace switcher.
        let custom_profile: Option<String> = self
            .state
            .active_profile
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("Voicemeeter Potato"))
            .map(str::to_owned);
        let has_custom_profile = custom_profile.is_some();
        let profile_label = custom_profile.unwrap_or_else(|| "Profiles".to_owned());
        let profile_btn = if collapsed {
            div()
                .id("sb-profile")
                .size(px(36.0))
                .mx_auto()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover))
                .child(icon(SLIDERS, 19.0, p.text_secondary))
        } else {
            div()
                .id("sb-profile")
                .w_full()
                .h(px(NAV_ROW_PX))
                .px(px(SPACE_3))
                .flex()
                .items_center()
                .gap(px(SPACE_3))
                .rounded(px(RADIUS_CONTROL))
                .text_color(p.text_secondary)
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                .child(icon(SLIDERS, 19.0, p.text_secondary))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(TEXT_BODY))
                                .font_weight(FontWeight::MEDIUM)
                                .child(profile_label),
                        )
                        .when(has_custom_profile, |d| {
                            d.child(
                                div()
                                    .text_size(px(TEXT_CAPTION - 1.5))
                                    .text_color(p.text_muted)
                                    .child("Saved Profile"),
                            )
                        }),
                )
                .child(icon(CHEVRON_DOWN, 12.0, p.text_muted))
        };

        let support_tile = rail_tile(
            "sb-support",
            icon(HEART, 20.0, p.text_secondary).into_any_element(),
            "Support",
            collapsed,
            &p,
        )
        .when(!collapsed, |d| {
            d.child(
                div()
                    .text_size(px(10.5))
                    .font_family(MONO_FONT_FAMILY)
                    .text_color(p.text_muted)
                    .child(format!("v{}", env!("CARGO_PKG_VERSION"))),
            )
        });

        let footer = div()
            .flex()
            .flex_col()
            .gap(px(RAIL_GAP_PX))
            .child(Self::popover_opener(profile_btn, PopoverKind::Menu, cx))
            .child(
                rail_tile(
                    "sb-wizard",
                    icon(SPARKLES, 20.0, p.text_secondary).into_any_element(),
                    "Setup Wizard",
                    collapsed,
                    &p,
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|view, _, _, cx| view.open_onboarding(cx))),
            )
            .child(Self::popover_opener(support_tile, PopoverKind::Support, cx))
            .child(
                rail_tile(
                    "sb-help",
                    icon(HELP_CIRCLE, 20.0, p.text_secondary).into_any_element(),
                    "Help & Guide",
                    collapsed,
                    &p,
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|view, _, _, cx| view.toggle_help(cx))),
            );

        div()
            .id("apple-sidebar")
            .flex_none()
            .w(px(width))
            .h_full()
            .px(px(if collapsed { SPACE_2 } else { SPACE_3 }))
            .py(px(SPACE_3))
            .flex()
            .flex_col()
            .justify_between()
            .bg(p.bg_sidebar)
            .border_r_1()
            .border_color(p.border_subtle)
            .child(nav_col)
            .child(footer)
    }

    fn render_nav_row(
        &self,
        page: NavPage,
        collapsed: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.active_page == page;
        let rec_live = page == NavPage::Recorder && self.recorder.is_recording;
        let tint = if active {
            p.text_accent
        } else if rec_live {
            p.danger
        } else {
            p.text_secondary
        };

        let group: SharedString = format!("nav-{page:?}").into();
        let row = div()
            .id(ElementId::Name(group.clone()))
            .group(group.clone())
            .relative()
            .w_full()
            .h(px(NAV_ROW_PX))
            .px(px(if collapsed { 0.0 } else { SPACE_3 }))
            .flex()
            .items_center()
            .when(collapsed, |d| d.justify_center())
            .gap(px(SPACE_3))
            .rounded(px(RADIUS_CONTROL))
            .cursor_pointer()
            .map(|d| {
                if active {
                    d.bg(p.bg_active).text_color(p.text_primary)
                } else {
                    d.text_color(p.text_secondary)
                        .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| view.navigate(page, cx)))
            .child(
                icon(nav_icon(page), 20.0, tint).when(!active && !rec_live, |i| {
                    i.group_hover(group, |s| s.text_color(p.text_primary))
                }),
            );

        if collapsed {
            return row.when(rec_live, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(6.0))
                        .right(px(6.0))
                        .size(px(6.0))
                        .rounded(px(RADIUS_PILL))
                        .bg(p.danger),
                )
            });
        }

        row.child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(TEXT_BODY))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .child(page.label()),
        )
        .when(rec_live, |d| {
            d.child(
                div()
                    .size(px(7.0))
                    .flex_none()
                    .rounded(px(RADIUS_PILL))
                    .bg(p.danger),
            )
        })
    }
}
