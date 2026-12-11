//! 50px matte hardware header: brand mark + wordmark, centered Simple | Pro segmented
//! control, right action cluster, and native window controls.

use std::rc::Rc;

use gpui::assets::IconName;
use gpui::{
    div, prelude::*, px, Context, Div, FontWeight, Hsla, MouseButton, Window, WindowControlArea,
};

use crate::ui::components::controls::{button, segmented, ViewAction};
use crate::ui::design::icons::{
    brand_mark, icon, ARROW_DOWN, EYE, HELP_CIRCLE, MINI_WINDOW, MOON, PLUS, SUN, WIN_CLOSE,
    WIN_MAX, WIN_MIN, WIN_RESTORE,
};
use crate::ui::design::theme::alpha;
use crate::ui::design::tokens::{
    CONTROL_MD_PX, RADIUS_CONTROL, RADIUS_PILL, SPACE_1, SPACE_2, SPACE_3, SPACE_4,
    TITLEBAR_HEIGHT_PX,
};
use crate::ui::design::typography::{TEXT_CAPTION, TEXT_SECTION};
use crate::ui::model::{NavPage, UiMode};
use crate::ui::overlays::popovers::PopoverKind;
use crate::ui::state::{MixerView, UpdateStatus};

impl MixerView {
    pub(crate) fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let pro = self.is_pro();
        let running = self.engine_status.running;
        let hidden = self.hidden_count();

        let brand = div()
            .flex()
            .items_center()
            .gap(px(SPACE_3))
            .pl(px(SPACE_4))
            .pr(px(SPACE_2))
            .h_full()
            .window_control_area(WindowControlArea::Drag)
            .child(brand_mark(30.0, &p))
            .child(
                div()
                    .text_size(px(TEXT_SECTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("AudLink"),
            )
            .child(div().size(px(8.0)).rounded(px(RADIUS_PILL)).bg(if running {
                p.success
            } else {
                p.text_muted
            }));

        let simple_action: ViewAction = Rc::new(|v, cx| v.set_ui_mode(UiMode::Simple, cx));
        let pro_action: ViewAction = Rc::new(|v, cx| v.set_ui_mode(UiMode::Pro, cx));
        let mode = segmented(
            "mode",
            vec![
                ("Simple".into(), !pro, simple_action),
                ("Pro".into(), pro, pro_action),
            ],
            &p,
            cx,
        );

        let theme_icon = if self.is_dark() { SUN } else { MOON };
        // 34px square toolbar hit target with an 18px stroke icon and a matte hover plate.
        let tool_btn = |id: &'static str, name: IconName| {
            div()
                .id(id)
                .flex_none()
                .size(px(CONTROL_MD_PX))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(name, 18.0, p.text_secondary))
        };

        let actions = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(SPACE_1))
            .pr(px(SPACE_2))
            .child(
                tool_btn("tb-help", HELP_CIRCLE)
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_help(cx))),
            )
            .when(self.active_page == NavPage::Mixer, |d| {
                d.child(Self::popover_opener(
                    button("tb-add", Some(PLUS), "Add Channel", &p)
                        .h(px(CONTROL_MD_PX))
                        .mx(px(SPACE_1)),
                    PopoverKind::Add,
                    cx,
                ))
                .when(hidden > 0, |d| {
                    d.child(Self::popover_opener(
                        button("tb-hidden", Some(EYE), format!("Hidden ({hidden})"), &p)
                            .h(px(CONTROL_MD_PX))
                            .mr(px(SPACE_1)),
                        PopoverKind::Hidden,
                        cx,
                    ))
                })
            })
            .when_some(
                match &self.update_status {
                    UpdateStatus::Available(rel) => Some(rel.version.clone()),
                    _ => None,
                },
                |d, version| {
                    d.child(
                        div()
                            .id("tb-update")
                            .h(px(28.0))
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .rounded(px(RADIUS_PILL))
                            .bg(p.accent_subtle)
                            .text_color(p.accent)
                            .text_size(px(TEXT_CAPTION))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|s| s.bg(alpha(p.accent, 0.26)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(
                                cx.listener(|view, _, _, cx| view.navigate(NavPage::Settings, cx)),
                            )
                            .child(icon(ARROW_DOWN, 14.0, p.accent))
                            .child(format!("Update v{version}")),
                    )
                },
            )
            .child(
                tool_btn("tb-mini", MINI_WINDOW)
                    .on_click(cx.listener(|view, _, window, cx| view.toggle_mini_mode(window, cx))),
            )
            .child(
                tool_btn("tb-theme", theme_icon)
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_appearance(cx))),
            );

        let win_btn = |id: &'static str, data: IconName, hover: Hsla| {
            div()
                .id(id)
                .w(px(46.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(data, 16.0, p.text_secondary))
        };
        let max_icon = if crate::ui::is_window_maximized(window) {
            WIN_RESTORE
        } else {
            WIN_MAX
        };
        let window_controls = div()
            .flex()
            .h_full()
            .child(
                win_btn("win-min", WIN_MIN, p.bg_hover)
                    .on_click(cx.listener(|view, _, window, cx| view.handle_minimize(window, cx))),
            )
            .child(
                win_btn("win-max", max_icon, p.bg_hover).on_click(cx.listener(
                    |_, _, window, cx| {
                        crate::ui::toggle_maximize_window(window);
                        cx.notify();
                    },
                )),
            )
            .child(
                win_btn("win-close", WIN_CLOSE, p.danger)
                    .on_click(cx.listener(|view, _, window, cx| view.handle_close(window, cx))),
            );

        let drag_spacer = || {
            div()
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag)
        };
        // Equal-basis side columns keep Simple | Pro optically centered in the window.
        let side = || {
            div()
                .flex_1()
                .flex_basis(px(0.0))
                .min_w(px(0.0))
                .h_full()
                .flex()
                .items_center()
        };

        div()
            .h(px(TITLEBAR_HEIGHT_PX))
            .flex_none()
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .bg(p.bg_sidebar)
            .border_b_1()
            .border_color(p.border_subtle)
            .child(side().child(brand).child(drag_spacer()))
            .child(mode)
            .child(
                side()
                    .justify_end()
                    .child(drag_spacer())
                    .child(actions)
                    .child(window_controls),
            )
    }
}
