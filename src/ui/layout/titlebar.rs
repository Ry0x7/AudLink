//! 50px matte hardware header: brand mark + wordmark, centered engine telemetry
//! pill, right action cluster, and native window controls.

use gpui::assets::IconName;
use gpui::{
    div, prelude::*, px, Context, Div, FontWeight, Hsla, MouseButton, Window, WindowControlArea,
};

use crate::ui::components::controls::button_raw;
use crate::ui::design::icons::{
    brand_mark, icon, ARROW_DOWN, EYE, HEART, HELP_CIRCLE, MENU, MINI_WINDOW, MOON, PLUS, SUN,
    WIN_CLOSE, WIN_MAX, WIN_MIN, WIN_RESTORE,
};
use crate::ui::design::theme::{alpha, ink_on};
use crate::ui::design::tokens::{
    CONTROL_MD_PX, RADIUS_CONTROL, RADIUS_PILL, SIDEBAR_COLLAPSED_PX, SPACE_1, SPACE_2, SPACE_3,
    TITLEBAR_HEIGHT_PX,
};
use crate::ui::design::typography::{tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_SECTION};
use crate::ui::model::NavPage;
use crate::ui::overlays::popovers::PopoverKind;
use crate::ui::pages::settings::SettingsTab;
use crate::ui::state::{MixerView, UpdateStatus};

impl MixerView {
    pub(crate) fn render_titlebar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let running = self.engine_status.running;
        let hidden = self.hidden_count();

        let brand = div()
            .flex()
            .items_center()
            .gap(px(SPACE_3))
            .pl(px(SPACE_1))
            .pr(px(SPACE_2))
            .h_full()
            .window_control_area(WindowControlArea::Drag)
            .child(brand_mark(30.0, &p))
            .child(
                div()
                    .text_size(px(TEXT_SECTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("AudTato"),
            )
            .child(div().size(px(8.0)).rounded(px(RADIUS_PILL)).bg(if running {
                p.success
            } else {
                p.text_muted
            }));

        let sr_khz = f64::from(self.engine_status.sample_rate) / 1000.0;
        let lat_ms = f64::from(self.engine_status.buffer_frames) * 1000.0
            / f64::from(self.engine_status.sample_rate.max(1));
        let fmt_tag = if self.engine_status.exclusive_active {
            "EXCL"
        } else {
            "SHRD"
        };
        let xruns = self.engine_status.xrun_count;
        let pro = self.is_pro();
        let (pill_label, status_color) = if pro {
            let color = if xruns > 0 {
                p.warn
            } else if self.engine_status.exclusive_active {
                p.success
            } else {
                p.text_secondary
            };
            (
                format!("{sr_khz:.1}k · {lat_ms:.1}ms · {fmt_tag} · {xruns} XR"),
                color,
            )
        } else if xruns > 0 {
            ("Audio Dropouts".to_owned(), p.warn)
        } else if !running {
            ("Paused".to_owned(), p.text_muted)
        } else if self.state.master.discord_stream_safe {
            ("Discord Safe".to_owned(), p.success)
        } else if self.state.engine.safe_buffer_mode {
            ("Safe Mode".to_owned(), p.accent)
        } else {
            ("Live".to_owned(), p.success)
        };
        let mut telemetry = div()
            .id("tb-pro-telemetry")
            .flex_none()
            .h(px(26.0))
            .px(px(if pro { 9.0 } else { 11.0 }))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded(px(RADIUS_PILL))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if xruns > 0 {
                alpha(p.warn, 0.45)
            } else {
                p.border_subtle
            })
            .text_size(px(if pro { 10.5 } else { 11.0 }))
            .text_color(status_color)
            .cursor_pointer()
            .hover(|s| s.bg(p.bg_hover).border_color(p.border_default))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, _, cx| {
                view.settings_tab = SettingsTab::Audio;
                view.navigate(NavPage::Settings, cx);
            }));
        if pro {
            telemetry = telemetry
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums());
        } else {
            telemetry = telemetry.font_weight(FontWeight::MEDIUM).child(
                div()
                    .size(px(6.0))
                    .rounded(px(RADIUS_PILL))
                    .bg(status_color),
            );
        }
        let telemetry = telemetry.child(pill_label);

        let center_cluster = div().flex_none().flex().items_center().child(telemetry);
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

        // Match `tool_btn` geometry without pre-binding `on_mouse_down`, since `popover_opener` owns it.
        let support_btn = div()
            .id("tb-support")
            .flex_none()
            .size(px(CONTROL_MD_PX))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_CONTROL))
            .cursor_pointer()
            .hover(|s| s.bg(p.bg_hover))
            .child(icon(HEART, 18.0, p.text_secondary));

        let actions = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(SPACE_1))
            .pr(px(SPACE_2))
            .child(Self::popover_opener(support_btn, PopoverKind::Support, cx))
            .child(
                tool_btn("tb-help", HELP_CIRCLE)
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_help(cx))),
            )
            .when(self.active_page == NavPage::Mixer, |d| {
                d.child(Self::popover_opener(
                    button_raw("tb-add", Some(PLUS), "Add Channel", &p)
                        .h(px(CONTROL_MD_PX))
                        .mx(px(SPACE_1)),
                    PopoverKind::Add,
                    cx,
                ))
                .when(hidden > 0, |d| {
                    d.child(Self::popover_opener(
                        button_raw("tb-hidden", Some(EYE), format!("Hidden ({hidden})"), &p)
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
                            .text_color(p.text_accent)
                            .text_size(px(TEXT_CAPTION))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|s| s.bg(alpha(p.accent, 0.26)))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(
                                cx.listener(|view, _, _, cx| view.navigate(NavPage::Settings, cx)),
                            )
                            .child(icon(ARROW_DOWN, 14.0, p.text_accent))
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

        let win_btn = |id: &'static str, data: IconName, hover: Hsla, hover_fg: Hsla| {
            div()
                .id(id)
                .group(id)
                .w(px(46.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    icon(data, 16.0, p.text_secondary)
                        .group_hover(id, move |s| s.text_color(hover_fg)),
                )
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
                win_btn("win-min", WIN_MIN, p.bg_hover, p.text_primary)
                    .on_click(cx.listener(|view, _, window, cx| view.handle_minimize(window, cx))),
            )
            .child(
                win_btn("win-max", max_icon, p.bg_hover, p.text_primary).on_click(cx.listener(
                    |_, _, window, cx| {
                        crate::ui::toggle_maximize_window(window);
                        cx.notify();
                    },
                )),
            )
            .child(
                win_btn("win-close", WIN_CLOSE, p.danger, ink_on(p.danger))
                    .on_click(cx.listener(|view, _, window, cx| view.handle_close(window, cx))),
            );

        let drag_spacer = || {
            div()
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag)
        };
        // Equal-basis side columns keep the center telemetry pill optically centered in the window.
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
            .child(
                side()
                    // Rail toggle sits outside the drag region (HTCAPTION would eat its clicks)
                    // and centers over the 56px icon rail.
                    .child(
                        tool_btn("tb-rail", MENU)
                            .ml(px((SIDEBAR_COLLAPSED_PX - CONTROL_MD_PX) / 2.0))
                            .on_click(
                                cx.listener(|view, _, window, cx| view.toggle_sidebar(window, cx)),
                            ),
                    )
                    .child(brand)
                    .child(drag_spacer()),
            )
            .child(center_cluster)
            .child(
                side()
                    .justify_end()
                    .child(drag_spacer())
                    .child(actions)
                    .child(window_controls),
            )
    }
}
