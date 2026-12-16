//! Dedicated per-app sub-mixer modal for Voicemeeter Potato Virtual Input strips:
//! roomy sliders, mute toggles, real extracted `.exe` app icons, full readable app names,
//! and quick Reset / Unmute actions.

use std::time::Duration;

use gpui::{
    div, ease_out_quint, img, prelude::*, px, Animation, AnimationExt, Context, Div, ElementId,
    FontWeight, IntoElement, MouseButton,
};

use crate::audio::app_discovery::display_name;
use crate::domain::models::EndpointAppSession;
use crate::ui::components::app_avatar::{channel_avatar, render_image_for_process};
use crate::ui::components::controls::{button, icon_button, slider, SliderInput};
use crate::ui::design::icons::{REFRESH, VOLUME, VOLUME_MUTED, WIN_CLOSE};
use crate::ui::design::theme::{alpha, modal_shadows, opaque, specular_top_rim, Palette};
use crate::ui::design::tokens::{RADIUS_CONTROL, RADIUS_MODAL, RADIUS_PILL};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_BODY, TEXT_CAPTION, TEXT_CONTROL, TEXT_SECTION,
};
use crate::ui::model::{
    app_volume_scalar_to_slider, app_volume_slider_to_scalar, source_display_name,
};
use crate::ui::pages::channel_card::sessions_for_channel;
use crate::ui::state::{clamp_scroll_y, MixerView};

/// Clean, human-readable label for a live endpoint app session.
pub(crate) fn session_clean_display_name(sess: &EndpointAppSession) -> String {
    let cleaned = display_name(&sess.process_name);
    if !cleaned.is_empty() {
        return cleaned;
    }
    let fallback = sess.display_name.trim();
    if !fallback.is_empty() {
        fallback.to_owned()
    } else {
        "Application".to_owned()
    }
}

fn modal_app_icon(sess: &EndpointAppSession, label: &str, p: &Palette) -> Div {
    if let Some(render_img) = render_image_for_process(&sess.process_name, Some(sess.pid)) {
        return div()
            .flex_none()
            .size(px(30.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.0))
            .overflow_hidden()
            .child(img(render_img).size(px(30.0)).rounded(px(7.0)));
    }
    let initial = label
        .trim()
        .chars()
        .next()
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "A".to_owned());
    div()
        .flex_none()
        .size(px(30.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .bg(alpha(p.accent, 0.14))
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.text_accent)
        .child(initial)
}

impl MixerView {
    pub(crate) fn render_apps_modal(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let ch_id = self.apps_modal_channel?;
        let ch = self.channel(ch_id)?.clone();
        let p = self.palette();
        let dark = self.is_dark();

        let strip_sessions: Vec<EndpointAppSession> = sessions_for_channel(
            &ch,
            &self.state.channels,
            &self.devices,
            &self.endpoint_sessions,
        )
        .into_iter()
        .cloned()
        .collect();
        let count = strip_sessions.len();
        let any_muted = strip_sessions.iter().any(|s| s.muted);
        let any_non_unity = strip_sessions.iter().any(|s| (s.volume - 1.0).abs() > 0.01);
        let source_label = source_display_name(&ch.source, &self.devices);
        let subtitle = if count == 0 {
            format!("{source_label} · No active audio sessions")
        } else {
            format!(
                "{source_label} · {count} active app{}",
                if count == 1 { "" } else { "s" }
            )
        };

        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.0))
            .pb(px(14.0))
            .border_b_1()
            .border_color(p.border_subtle)
            .child(channel_avatar(&ch, 34.0, &p))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(TEXT_SECTION))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child(format!("{} · Apps", ch.name)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child(subtitle),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(any_muted, |d| {
                        d.child(
                            button("apps-modal-unmute-all", None, "Unmute All", &p)
                                .h(px(28.0))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.unmute_channel_app_sessions(ch_id, cx);
                                })),
                        )
                    })
                    .when(count > 0 && any_non_unity, |d| {
                        d.child(
                            button("apps-modal-reset-all", None, "Reset 100%", &p)
                                .h(px(28.0))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.reset_channel_app_sessions(ch_id, cx);
                                })),
                        )
                    })
                    .child(
                        icon_button("apps-modal-refresh", REFRESH, p.text_secondary, &p).on_click(
                            cx.listener(|view, _, _, cx| {
                                view.refresh_endpoint_sessions(cx);
                            }),
                        ),
                    )
                    .child(
                        icon_button("apps-modal-close", WIN_CLOSE, p.text_secondary, &p)
                            .on_click(cx.listener(|view, _, _, cx| view.close_apps_modal(cx))),
                    ),
            );

        let body: gpui::AnyElement = if strip_sessions.is_empty() {
            div()
                .w_full()
                .py(px(40.0))
                .px(px(20.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(TEXT_BODY))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child("No active apps on this strip"),
                )
                .child(
                    div()
                        .max_w(px(360.0))
                        .text_center()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_muted)
                        .child("Apps playing audio to this input appear here automatically with individual volume and mute controls."),
                )
                .child(
                    button("apps-modal-empty-refresh", Some(REFRESH), "Refresh Sessions", &p)
                        .mt(px(4.0))
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.refresh_endpoint_sessions(cx);
                        })),
                )
                .into_any_element()
        } else {
            let mut list = div().w_full().flex().flex_col();
            for (idx, sess) in strip_sessions.iter().enumerate() {
                let is_last = idx + 1 == count;
                let clean_name = session_clean_display_name(sess);
                let cur_vol = sess.volume.clamp(0.0, 1.0);
                let ui_pos = app_volume_scalar_to_slider(cur_vol);
                let muted = sess.muted;
                let pct = format!("{}%", (ui_pos * 100.0).round() as u32);
                let ep_vol = sess.endpoint_id.clone();
                let proc_vol = sess.process_name.clone();
                let pid_vol = sess.pid;
                let ep_mute = sess.endpoint_id.clone();
                let proc_mute = sess.process_name.clone();
                let pid_mute = sess.pid;
                let fill = if muted {
                    p.text_muted
                } else {
                    alpha(p.accent, 0.82)
                };

                let row = div()
                    .id(ElementId::Name(
                        format!("apps-modal-row-{}-{}-{}", ch_id.0, sess.pid, idx).into(),
                    ))
                    .w_full()
                    .h(px(56.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .rounded(px(RADIUS_CONTROL))
                    .hover(|s| s.bg(alpha(p.bg_hover, 0.55)))
                    .when(!is_last, |d| d.border_b_1().border_color(p.border_subtle))
                    .child(modal_app_icon(sess, &clean_name, &p))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(TEXT_BODY))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if muted { p.text_muted } else { p.text_primary })
                                    .child(clean_name),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .size(px(5.0))
                                            .flex_none()
                                            .rounded(px(RADIUS_PILL))
                                            .bg(if sess.active && !muted {
                                                p.success
                                            } else {
                                                p.text_muted
                                            }),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(11.0))
                                            .text_color(p.text_muted)
                                            .child(sess.process_name.clone()),
                                    ),
                            ),
                    )
                    .child(div().w(px(172.0)).flex_none().child(slider(
                        ElementId::Name(
                            format!("apps-modal-sldr-{}-{}-{}", ch_id.0, sess.pid, idx).into(),
                        ),
                        false,
                        ui_pos,
                        fill,
                        &p,
                        cx,
                        move |view, input, cx| {
                            let next_pos = match input {
                                SliderInput::Set(v) => v.clamp(0.0, 1.0),
                                SliderInput::Step(d) => (ui_pos + d * 0.05).clamp(0.0, 1.0),
                                SliderInput::Reset => 1.0,
                            };
                            view.set_app_session_volume(
                                ep_vol.clone(),
                                proc_vol.clone(),
                                Some(pid_vol),
                                app_volume_slider_to_scalar(next_pos),
                                cx,
                            );
                        },
                    )))
                    .child(
                        div()
                            .w(px(42.0))
                            .flex_none()
                            .text_right()
                            .text_size(px(TEXT_CONTROL))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if muted {
                                p.text_muted
                            } else {
                                p.text_secondary
                            })
                            .child(pct),
                    )
                    .child(
                        icon_button(
                            ElementId::Name(
                                format!("apps-modal-mute-{}-{}-{}", ch_id.0, sess.pid, idx).into(),
                            ),
                            if muted { VOLUME_MUTED } else { VOLUME },
                            if muted { p.danger } else { p.text_secondary },
                            &p,
                        )
                        .size(px(30.0))
                        .when(muted, |d| d.bg(alpha(p.danger, 0.16)))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_app_session_mute(
                                ep_mute.clone(),
                                proc_mute.clone(),
                                Some(pid_mute),
                                cx,
                            );
                        })),
                    );
                list = list.child(row);
            }
            list.into_any_element()
        };

        Some(
            div()
                .id("apps-modal-layer")
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("apps-modal-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(p.scrim)
                        .occlude()
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|view, _, _, cx| view.close_apps_modal(cx)),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .id("apps-modal-card")
                                .w(px(560.0))
                                .max_h(px(560.0))
                                .overflow_hidden()
                                .rounded(px(RADIUS_MODAL))
                                .bg(opaque(p.bg_surface))
                                .border_1()
                                .border_color(p.border_subtle)
                                .shadow(modal_shadows(dark))
                                .flex()
                                .flex_col()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .flex_none()
                                        .h(px(1.0))
                                        .w_full()
                                        .bg(specular_top_rim(dark)),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .p(px(20.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(10.0))
                                        .child(header)
                                        .child(
                                            div()
                                                .id("apps-modal-scroll")
                                                .w_full()
                                                .max_h(px(420.0))
                                                .overflow_y_scroll()
                                                .track_scroll(&self.apps_modal_scroll)
                                                .on_scroll(cx.listener(|view, _, _, cx| {
                                                    clamp_scroll_y(&view.apps_modal_scroll);
                                                    cx.stop_propagation();
                                                }))
                                                .pr(px(4.0))
                                                .child(body),
                                        ),
                                )
                                .with_animation(
                                    ElementId::Name(
                                        format!("apps-modal-anim-{}", self.sheet_nonce).into(),
                                    ),
                                    Animation::new(Duration::from_millis(180))
                                        .with_easing(ease_out_quint()),
                                    |el, delta| el.opacity(0.25 + 0.75 * delta),
                                ),
                        ),
                ),
        )
    }
}
