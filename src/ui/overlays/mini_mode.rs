//! Compact `400×560` Mini Mode window: quick Mic Mute, Audition toggle, extracted `.exe`
//! app logos, horizontal per-channel sliders, and master bus faders.

use std::rc::Rc;

use gpui::assets::IconName;
use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, Hsla, IntoElement, MouseButton,
    Window, WindowControlArea,
};

use crate::domain::models::{AuditionMode, BananaBus, ChannelKind, ChannelState, OutputBus};
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{button, icon_button, segmented_compact, slider, ViewAction};
use crate::ui::components::meter_bar::horizontal_meter;
use crate::ui::design::icons::{
    brand_mark, icon, BROADCAST, HEADPHONES, MICROPHONE, MINI_WINDOW, RECORD_DOT, STOP_SQUARE,
    VOLUME, VOLUME_MUTED, WIN_CLOSE, WIN_MIN,
};
use crate::ui::design::theme::{alpha, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_CONTROL};
use crate::ui::model::{format_db, format_duration_ms, format_percent, gain_db_to_ratio};
use crate::ui::state::MixerView;

impl MixerView {
    pub(crate) fn render_mini_mode(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let pro = self.is_pro();
        let running = self.engine_status.running;
        let audition_mode = self.state.master.effective_audition_mode();
        let audition = audition_mode.to_output_bus();

        let mic_ch = self
            .state
            .channels
            .iter()
            .find(|c| c.kind == ChannelKind::Mic);
        let mic_muted = mic_ch.is_some_and(|c| c.stream_muted);
        let mic_id = mic_ch.map(|c| c.id);

        let hear_mix: ViewAction = Rc::new(|v, cx| v.set_audition_mode(AuditionMode::Monitor, cx));
        let hear_stream: ViewAction =
            Rc::new(|v, cx| v.set_audition_mode(AuditionMode::Stream, cx));
        let hear_both: ViewAction = Rc::new(|v, cx| v.set_audition_mode(AuditionMode::Both, cx));

        let win_btn = |id: &'static str, data: IconName, hover: Hsla| {
            div()
                .id(id)
                .w(px(36.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(icon(data, 13.0, p.text_secondary))
        };

        let header = div()
            .h(px(46.0))
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .bg(p.bg_sidebar)
            .border_b_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .pl(px(12.0))
                    .pr(px(8.0))
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .window_control_area(WindowControlArea::Drag)
                    .child(brand_mark(22.0, &p))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("AudLink"),
                    )
                    .child(div().size(px(6.0)).rounded(px(RADIUS_PILL)).bg(if running {
                        p.success
                    } else {
                        p.text_muted
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            .when_some(mic_id, |d, id| {
                d.child(
                    div()
                        .id("mini-mic-mute")
                        .mr(px(6.0))
                        .h(px(26.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .rounded(px(RADIUS_PILL))
                        .text_size(px(TEXT_CAPTION))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .map(|el| {
                            if mic_muted {
                                el.bg(alpha(p.danger, 0.18))
                                    .border_1()
                                    .border_color(alpha(p.danger, 0.45))
                                    .text_color(p.danger)
                            } else {
                                el.bg(p.bg_elevated)
                                    .border_1()
                                    .border_color(p.border_subtle)
                                    .text_color(p.text_primary)
                                    .hover(|s| s.bg(p.bg_hover))
                            }
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_channel_mute(id, OutputBus::Stream, cx);
                        }))
                        .child(icon(
                            MICROPHONE,
                            13.0,
                            if mic_muted { p.danger } else { p.accent },
                        ))
                        .child(if mic_muted { "Muted" } else { "Mic" }),
                )
            })
            .child(
                button("mini-expand", Some(MINI_WINDOW), "Expand", &p)
                    .h(px(26.0))
                    .mr(px(4.0))
                    .on_click(cx.listener(|view, _, window, cx| view.toggle_mini_mode(window, cx))),
            )
            .child(
                win_btn("mini-win-min", WIN_MIN, p.bg_hover)
                    .on_click(cx.listener(|view, _, window, cx| view.handle_minimize(window, cx))),
            )
            .child(
                win_btn("mini-win-close", WIN_CLOSE, p.danger)
                    .on_click(cx.listener(|view, _, window, cx| view.handle_close(window, cx))),
            );

        let subbar = div()
            .flex_none()
            .px(px(12.0))
            .py(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .bg(p.bg_surface)
            .border_b_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("Controlling"),
                    )
                    .child(segmented_compact(
                        "mini-audition",
                        vec![
                            (
                                "My Mix".into(),
                                audition_mode == AuditionMode::Monitor,
                                hear_mix,
                            ),
                            (
                                "Stream".into(),
                                audition_mode == AuditionMode::Stream,
                                hear_stream,
                            ),
                            (
                                "Both".into(),
                                audition_mode == AuditionMode::Both,
                                hear_both,
                            ),
                        ],
                        &p,
                        cx,
                    )),
            )
            .child(self.render_mini_rec_pill(&p, cx));

        let visible: Vec<ChannelState> = self
            .state
            .channels
            .iter()
            .filter(|c| !c.hidden)
            .cloned()
            .collect();

        let mut list = div()
            .id("mini-channel-list")
            .flex_1()
            .min_h(px(0.0))
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .overflow_y_scroll();

        for ch in &visible {
            list = list.child(self.render_mini_row(ch, audition, pro, &p, cx));
        }

        let master_bus = match audition {
            OutputBus::Monitor => BananaBus::A1,
            OutputBus::Stream => BananaBus::B1,
        };
        let master_state = self.state.master.bus(master_bus);
        let master_accent = if audition == OutputBus::Monitor {
            p.accent
        } else {
            p.success
        };
        let master_readout = if pro {
            format_db(master_state.gain_db)
        } else {
            format_percent(master_state.gain_db)
        };
        let master_meter = if audition == OutputBus::Monitor {
            self.meters.monitor_master
        } else {
            self.meters.stream_master
        };

        let footer = div()
            .flex_none()
            .px(px(12.0))
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .bg(p.bg_sidebar)
            .border_t_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(icon(
                                if audition == OutputBus::Monitor {
                                    HEADPHONES
                                } else {
                                    BROADCAST
                                },
                                14.0,
                                master_accent,
                            ))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(if audition == OutputBus::Monitor {
                                        "My Mix Master"
                                    } else {
                                        "Stream Master"
                                    }),
                            ),
                    )
                    .child(div().w(px(88.0)).child(horizontal_meter(master_meter, &p))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(slider(
                        "mini-master-fdr",
                        false,
                        gain_db_to_ratio(master_state.gain_db),
                        if master_state.muted {
                            p.text_muted
                        } else {
                            master_accent
                        },
                        &p,
                        cx,
                        move |view, input, cx| view.bus_slider_input(master_bus, input, cx),
                    )))
                    .child(
                        div()
                            .w(px(52.0))
                            .text_size(px(TEXT_CAPTION))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if master_state.muted {
                                p.text_muted
                            } else {
                                p.text_primary
                            })
                            .child(master_readout),
                    )
                    .child(
                        icon_button(
                            "mini-master-mute",
                            if master_state.muted {
                                VOLUME_MUTED
                            } else {
                                VOLUME
                            },
                            if master_state.muted {
                                p.danger
                            } else {
                                p.text_secondary
                            },
                            &p,
                        )
                        .when(master_state.muted, |d| d.bg(alpha(p.danger, 0.14)))
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.toggle_bus_mute(master_bus, cx)),
                        ),
                    ),
            );

        let _ = window;
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg_canvas)
            .child(header)
            .child(subbar)
            .child(list)
            .child(footer)
    }

    fn render_mini_row(
        &self,
        ch: &ChannelState,
        bus: OutputBus,
        pro: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = ch.id;
        let (gain, muted, accent) = match bus {
            OutputBus::Monitor => (ch.monitor_gain_db, ch.monitor_muted, p.accent),
            OutputBus::Stream => (ch.stream_gain_db, ch.stream_muted, p.success),
        };
        let readout = if pro {
            format_db(gain)
        } else {
            format_percent(gain)
        };
        let reading = self.reading_for_channel(id);

        div()
            .id(ElementId::Name(format!("mini-row-{}", id.0).into()))
            .px(px(10.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .rounded(px(RADIUS_CARD - 2.0))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_default)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(channel_avatar(ch, 28.0, p))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(ch.name.clone()),
                    )
                    .child(div().w(px(52.0)).child(horizontal_meter(reading, p)))
                    .child(
                        div()
                            .w(px(48.0))
                            .flex()
                            .justify_end()
                            .text_size(px(TEXT_CAPTION))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if muted {
                                p.text_muted
                            } else {
                                p.text_secondary
                            })
                            .child(readout),
                    )
                    .child(
                        icon_button(
                            ElementId::Name(format!("mini-mute-{}", id.0).into()),
                            if muted { VOLUME_MUTED } else { VOLUME },
                            if muted { p.danger } else { p.text_secondary },
                            p,
                        )
                        .size(px(24.0))
                        .rounded(px(RADIUS_CONTROL - 2.0))
                        .when(muted, |d| d.bg(alpha(p.danger, 0.14)))
                        .on_click(
                            cx.listener(move |view, _, _, cx| {
                                view.toggle_channel_mute(id, bus, cx)
                            }),
                        ),
                    ),
            )
            .child(slider(
                ElementId::Name(format!("mini-fdr-{}", id.0).into()),
                false,
                gain_db_to_ratio(gain),
                if muted { p.text_muted } else { accent },
                p,
                cx,
                move |view, input, cx| view.channel_slider_input(id, bus, input, cx),
            ))
    }

    fn render_mini_rec_pill(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let rec = self.recorder.is_recording;
        div()
            .id("mini-rec-btn")
            .h(px(24.0))
            .px(px(9.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .rounded(px(RADIUS_PILL))
            .text_size(px(TEXT_CAPTION))
            .font_family(MONO_FONT_FAMILY)
            .font_features(tabular_nums())
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .map(|d| {
                if rec {
                    d.bg(p.danger)
                        .text_color(p.white)
                        .child(icon(STOP_SQUARE, 11.0, p.white))
                        .child(format_duration_ms(self.recorder.elapsed_ms))
                } else {
                    d.bg(p.bg_elevated)
                        .border_1()
                        .border_color(p.border_subtle)
                        .text_color(p.text_secondary)
                        .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                        .child(icon(RECORD_DOT, 11.0, p.danger))
                        .child("Rec")
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, _, cx| view.toggle_recording(cx)))
    }
}
