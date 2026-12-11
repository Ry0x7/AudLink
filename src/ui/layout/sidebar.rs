//! Collapsible studio sidebar (`224px` full / `68px` icon rail) with 6 studio pages, live
//! profile selector, and quick Setup Wizard access. Active row = `bg_active` + 1px border.

use gpui::assets::IconName;
use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, MouseButton, SharedString, Stateful,
};

use crate::ui::components::controls::icon_button;
use crate::ui::design::icons::{
    icon, CHEVRON_DOWN, EQ_BANDS, GEAR, MIXER, PAD_GRID, ROUTING, SIDEBAR, SPARKLES, TAPE_REEL,
};
use crate::ui::design::theme::Palette;
use crate::ui::design::tokens::{
    CONTROL_MD_PX, CONTROL_SM_PX, NAV_ROW_PX, RADIUS_CONTROL, RADIUS_PILL, SIDEBAR_COLLAPSED_PX,
    SIDEBAR_WIDTH_PX, SPACE_1, SPACE_2, SPACE_3,
};
use crate::ui::design::typography::{TEXT_BODY, TEXT_CONTROL};
use crate::ui::model::NavPage;
use crate::ui::overlays::popovers::PopoverKind;
use crate::ui::state::MixerView;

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

impl MixerView {
    pub(crate) fn render_sidebar(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let collapsed = self.sidebar_collapsed;
        let width = if collapsed {
            SIDEBAR_COLLAPSED_PX
        } else {
            SIDEBAR_WIDTH_PX
        };

        let mut nav_col = div().flex().flex_col().gap(px(SPACE_1));
        for page in NavPage::ALL {
            nav_col = nav_col.child(self.render_nav_row(page, collapsed, &p, cx));
        }

        let profile_name = self
            .state
            .active_profile
            .clone()
            .unwrap_or_else(|| "Studio".to_owned());

        let footer = if collapsed {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .pt(px(8.0))
                .border_t_1()
                .border_color(p.border_subtle)
                .child(Self::popover_opener(
                    icon_button("sb-prof-rail", SPARKLES, p.accent, &p),
                    PopoverKind::Menu,
                    cx,
                ))
                .child(
                    icon_button("sb-collapse-rail", SIDEBAR, p.text_secondary, &p)
                        .on_click(cx.listener(|view, _, _, cx| view.toggle_sidebar(cx))),
                )
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(SPACE_2))
                .pt(px(SPACE_3))
                .border_t_1()
                .border_color(p.border_subtle)
                .child(Self::popover_opener(
                    div()
                        .id("sb-profile-pill")
                        .w_full()
                        .h(px(CONTROL_MD_PX))
                        .px(px(SPACE_3))
                        .flex()
                        .items_center()
                        .gap(px(SPACE_2))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(p.bg_elevated)
                        .border_1()
                        .border_color(p.border_default)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.bg_hover))
                        .child(
                            div()
                                .size(px(7.0))
                                .flex_none()
                                .rounded(px(RADIUS_PILL))
                                .bg(p.accent),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(profile_name),
                        )
                        .child(icon(CHEVRON_DOWN, 16.0, p.text_muted)),
                    PopoverKind::Menu,
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id("sb-wizard")
                                .flex_1()
                                .h(px(CONTROL_SM_PX))
                                .px(px(SPACE_2))
                                .flex()
                                .items_center()
                                .gap(px(SPACE_2))
                                .rounded(px(RADIUS_CONTROL))
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|view, _, _, cx| view.open_onboarding(cx)))
                                .child(icon(SPARKLES, 16.0, p.text_muted))
                                .child("Setup Wizard"),
                        )
                        .child(
                            icon_button("sb-collapse", SIDEBAR, p.text_secondary, &p)
                                .on_click(cx.listener(|view, _, _, cx| view.toggle_sidebar(cx))),
                        ),
                )
        };

        div()
            .id("apple-sidebar")
            .flex_none()
            .w(px(width))
            .h_full()
            .p(px(if collapsed { SPACE_2 } else { SPACE_3 }))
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
            p.accent
        } else if rec_live {
            p.danger
        } else {
            p.text_muted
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
            .border_1()
            .cursor_pointer()
            .map(|d| {
                if active {
                    d.bg(p.bg_active)
                        .border_color(p.border_default)
                        .text_color(p.text_primary)
                } else {
                    d.border_color(gpui::transparent_black())
                        .text_color(p.text_secondary)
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
