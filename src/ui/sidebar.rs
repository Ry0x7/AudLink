//! Collapsible Apple Sequoia sidebar (`196px` full / `56px` icon rail) with 6 studio pages,
//! live profile switcher pill, and quick Setup Wizard / Reset access.

use gpui::{div, prelude::*, px, Context, Div, ElementId, FontWeight, MouseButton, Stateful};

use crate::ui::controls::icon_button;
use crate::ui::icons::{
    icon, CHEVRON_DOWN, EQ_BANDS, GEAR, MIXER, PAD_GRID, ROUTING, SIDEBAR, SPARKLES, TAPE_REEL,
};
use crate::ui::mixer_view::MixerView;
use crate::ui::overlays::PopoverKind;
use crate::ui::theme::{
    alpha, NavPage, Palette, RADIUS_CONTROL, RADIUS_PILL, SIDEBAR_COLLAPSED_PX, SIDEBAR_WIDTH_PX,
};

pub(crate) const fn nav_icon(page: NavPage) -> &'static [u8] {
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

        let mut nav_col = div().flex().flex_col().gap(px(3.0));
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
                .border_color(p.hairline)
                .child(Self::popover_opener(
                    icon_button("sb-prof-rail", SPARKLES, p.blue, &p),
                    PopoverKind::Menu,
                    cx,
                ))
                .child(
                    icon_button("sb-collapse-rail", SIDEBAR, p.ink2, &p)
                        .on_click(cx.listener(|view, _, _, cx| view.toggle_sidebar(cx))),
                )
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .pt(px(10.0))
                .border_t_1()
                .border_color(p.hairline)
                .child(Self::popover_opener(
                    div()
                        .id("sb-profile-pill")
                        .w_full()
                        .h(px(32.0))
                        .px(px(10.0))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(p.elevated)
                        .border_1()
                        .border_color(p.hairline)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover))
                        .child(
                            div()
                                .size(px(7.0))
                                .flex_none()
                                .rounded(px(RADIUS_PILL))
                                .bg(p.blue),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.ink)
                                .child(profile_name),
                        )
                        .child(icon(CHEVRON_DOWN, 12.0, p.ink3)),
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
                                .h(px(28.0))
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .rounded(px(RADIUS_CONTROL))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.ink2)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.hover).text_color(p.ink))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|view, _, _, cx| view.open_onboarding(cx)))
                                .child(icon(SPARKLES, 13.0, p.ink2))
                                .child("Setup Wizard"),
                        )
                        .child(
                            icon_button("sb-collapse", SIDEBAR, p.ink2, &p)
                                .on_click(cx.listener(|view, _, _, cx| view.toggle_sidebar(cx))),
                        ),
                )
        };

        div()
            .id("apple-sidebar")
            .flex_none()
            .w(px(width))
            .h_full()
            .p(px(if collapsed { 8.0 } else { 10.0 }))
            .flex()
            .flex_col()
            .justify_between()
            .bg(p.titlebar)
            .border_r_1()
            .border_color(p.hairline)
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
            p.blue
        } else if rec_live {
            p.red
        } else {
            p.ink2
        };

        let row = div()
            .id(ElementId::Name(format!("nav-{page:?}").into()))
            .relative()
            .w_full()
            .h(px(36.0))
            .px(px(if collapsed { 0.0 } else { 10.0 }))
            .flex()
            .items_center()
            .when(collapsed, |d| d.justify_center())
            .gap(px(10.0))
            .rounded(px(RADIUS_CONTROL))
            .cursor_pointer()
            .map(|d| {
                if active {
                    d.bg(alpha(p.blue, 0.14)).text_color(p.ink)
                } else {
                    d.text_color(p.ink2)
                        .hover(|s| s.bg(p.hover).text_color(p.ink))
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| view.navigate(page, cx)))
            .when(active, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(0.0))
                        .top(px(8.0))
                        .bottom(px(8.0))
                        .w(px(3.0))
                        .rounded(px(RADIUS_PILL))
                        .bg(p.blue),
                )
            })
            .child(icon(nav_icon(page), 17.0, tint));

        if collapsed {
            return row.when(rec_live, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(6.0))
                        .right(px(6.0))
                        .size(px(6.0))
                        .rounded(px(RADIUS_PILL))
                        .bg(p.red),
                )
            });
        }

        row.child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(12.5))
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
                    .bg(p.red),
            )
        })
    }
}
