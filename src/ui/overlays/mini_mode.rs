//! Compact `400×560` Mini Mode window: quick Mic Mute, Audition/Bus switcher, extracted `.exe`
//! app logos, calm hairline-separated channel rows, hidden-by-default empty placeholders,
//! and master bus fader.

use gpui::assets::IconName;
use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, Hsla, IntoElement, MouseButton,
    Window, WindowControlArea,
};

use crate::domain::models::{AudioSource, AuditionTarget, ChannelKind, ChannelState, MixColumnId};
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{icon_button, slider};
use crate::ui::components::live_meters::{MeterKey, MeterSource};
use crate::ui::design::icons::{
    brand_mark, icon, BROADCAST, EYE, EYE_OFF, HEADPHONES, MICROPHONE, MINI_WINDOW, PLUS,
    RECORD_DOT, SLIDERS, STOP_SQUARE, VOLUME, VOLUME_MUTED, WIN_CLOSE, WIN_MIN,
};
use crate::ui::design::theme::{alpha, ink_on, parse_hex_color, Palette};
use crate::ui::design::tokens::{RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_CONTROL};
use crate::ui::model::{format_db, format_duration_ms, format_percent, gain_db_to_ratio};
use crate::ui::state::MixerView;

/// Returns `true` when a channel is an unconfigured placeholder (no source bound and not routed
/// to the currently controlled mix), so Mini Mode can hide clutter like empty `HW Input 2/3`
/// slots by default while offering an on-demand reveal toggle.
pub(crate) fn is_mini_empty_placeholder(ch: &ChannelState, active_col: MixColumnId) -> bool {
    matches!(ch.source, AudioSource::None) && !ch.is_routed_to_mix(active_col)
}

impl MixerView {
    pub(crate) fn render_mini_mode(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let pro = self.is_pro();
        let vm = self.state.master.voicemeeter_mode;
        let running = self.engine_status.running;
        let visible_mixes = self.state.ordered_visible_mix_columns();
        let active_target = self
            .state
            .master
            .effective_audition_target(&self.state.custom_mixes);
        let active_col = match active_target {
            AuditionTarget::Stream if visible_mixes.contains(&MixColumnId::Stream) => {
                MixColumnId::Stream
            }
            AuditionTarget::Custom { id }
                if visible_mixes.contains(&MixColumnId::Custom { id }) =>
            {
                MixColumnId::Custom { id }
            }
            _ => visible_mixes
                .first()
                .copied()
                .unwrap_or(MixColumnId::Monitor),
        };

        let mic_ch = self
            .state
            .channels
            .iter()
            .find(|c| c.kind == ChannelKind::Mic);
        let mic_muted = mic_ch.is_some_and(|c| c.all_routed_muted(&visible_mixes));
        let mic_id = mic_ch.map(|c| c.id);

        let win_btn = |id: &'static str, data: IconName, hover: Hsla, hover_fg: Hsla| {
            div()
                .id(id)
                .group(id)
                .w(px(34.0))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    icon(data, 12.5, p.text_secondary)
                        .group_hover(id, move |s| s.text_color(hover_fg)),
                )
        };

        let header = div()
            .h(px(44.0))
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
                    .child(brand_mark(20.0, &p))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("AudTato"),
                    )
                    .child(div().size(px(5.5)).rounded(px(RADIUS_PILL)).bg(if running {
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
                        .px(px(9.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .rounded(px(RADIUS_PILL))
                        .text_size(px(TEXT_CAPTION))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .map(|el| {
                            if mic_muted {
                                el.bg(alpha(p.danger, 0.20))
                                    .text_color(p.danger)
                                    .hover(|s| s.bg(alpha(p.danger, 0.28)))
                            } else {
                                el.bg(p.bg_surface)
                                    .text_color(p.text_primary)
                                    .hover(|s| s.bg(p.bg_hover))
                            }
                        })
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_channel_mute_all(id, cx);
                        }))
                        .child(icon(
                            MICROPHONE,
                            12.5,
                            if mic_muted { p.danger } else { p.accent },
                        ))
                        .child(if mic_muted { "Muted" } else { "Mic" }),
                )
            })
            .child(
                div()
                    .id("mini-expand")
                    .mr(px(4.0))
                    .h(px(26.0))
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(p.bg_surface)
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_secondary)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|view, _, window, cx| view.toggle_mini_mode(window, cx)))
                    .child(icon(MINI_WINDOW, 12.0, p.text_secondary))
                    .child("Expand"),
            )
            .child(
                win_btn("mini-win-min", WIN_MIN, p.bg_hover, p.text_primary)
                    .on_click(cx.listener(|view, _, window, cx| view.handle_minimize(window, cx))),
            )
            .child(
                win_btn("mini-win-close", WIN_CLOSE, p.danger, ink_on(p.danger))
                    .on_click(cx.listener(|view, _, window, cx| view.handle_close(window, cx))),
            );

        // Clean borderless mix/bus selector bar that stays spacious at 400px even with 8 Potato buses.
        let mut mix_tabs = div()
            .id("mini-audition-tabs")
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .p(px(2.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(alpha(p.bg_inset, 0.85))
            .overflow_x_scroll();

        for &col in &visible_mixes {
            let label = if vm {
                self.compact_bus_chip_label(col)
            } else {
                match col {
                    MixColumnId::Monitor => self.state.master.monitor_display_name().to_owned(),
                    MixColumnId::Stream => self.state.master.stream_display_name().to_owned(),
                    MixColumnId::Custom { id } => self
                        .state
                        .custom_mixes
                        .iter()
                        .find(|m| m.id == id)
                        .map_or_else(|| "Mix".to_owned(), |m| m.name.clone()),
                }
            };
            let active = active_col == col;
            let (_, _, _, tag) = self.mix_column_meta(col, &p);
            mix_tabs = mix_tabs.child(
                div()
                    .id(ElementId::Name(format!("mini-aud-{tag}").into()))
                    .flex_none()
                    .h(px(22.0))
                    .px(px(if vm { 6.5 } else { 9.0 }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_CONTROL - 2.0))
                    .bg(if active {
                        p.bg_surface
                    } else {
                        gpui::transparent_black()
                    })
                    .text_size(px(if vm { 10.5 } else { 11.0 }))
                    .when(vm, |d| {
                        d.font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                    })
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(if active { p.text_primary } else { p.text_muted })
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .hover(move |s| {
                        if active {
                            s
                        } else {
                            s.bg(p.bg_hover).text_color(p.text_secondary)
                        }
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.audition_mix_column(col, cx);
                    }))
                    .child(label),
            );
        }

        let subbar = div()
            .flex_none()
            .px(px(12.0))
            .py(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .bg(p.bg_sidebar)
            .border_b_1()
            .border_color(p.border_subtle)
            .child(mix_tabs)
            .child(self.render_mini_rec_pill(&p, cx));

        let (master_name, master_gain, master_muted, master_accent, master_icon, master_meter_src) =
            match active_col {
                MixColumnId::Monitor => (
                    self.state.master.monitor_display_name().to_owned(),
                    self.state.master.monitor.gain_db,
                    self.state.master.monitor.muted,
                    p.accent,
                    HEADPHONES,
                    MeterSource::MonitorMaster,
                ),
                MixColumnId::Stream => (
                    self.state.master.stream_display_name().to_owned(),
                    self.state.master.stream.gain_db,
                    self.state.master.stream.muted,
                    p.success,
                    BROADCAST,
                    MeterSource::StreamMaster,
                ),
                MixColumnId::Custom { id } => {
                    if let Some(mix) = self.state.custom_mixes.iter().find(|m| m.id == id) {
                        (
                            mix.name.clone(),
                            mix.gain_db,
                            mix.muted,
                            p.tint_on_surface(parse_hex_color(&mix.color_accent, p.accent)),
                            SLIDERS,
                            MeterSource::CustomMix(id),
                        )
                    } else {
                        (
                            "Mix".to_owned(),
                            0.0,
                            false,
                            p.accent,
                            SLIDERS,
                            MeterSource::MonitorMaster,
                        )
                    }
                }
            };

        let visible_channels: Vec<&ChannelState> =
            self.state.channels.iter().filter(|c| !c.hidden).collect();
        let (empty_placeholders, active_channels): (Vec<&ChannelState>, Vec<&ChannelState>) =
            visible_channels
                .into_iter()
                .partition(|c| is_mini_empty_placeholder(c, active_col));
        let empty_count = empty_placeholders.len();

        let mut list = div()
            .id("mini-channel-list")
            .flex_1()
            .min_h(px(0.0))
            .px(px(12.0))
            .py(px(6.0))
            .flex()
            .flex_col()
            .overflow_y_scroll();

        for ch in &active_channels {
            list = list.child(self.render_mini_row(
                ch,
                active_col,
                &master_name,
                master_accent,
                pro,
                &p,
                cx,
            ));
        }

        if self.mini_show_empty {
            for ch in &empty_placeholders {
                list = list.child(self.render_mini_row(
                    ch,
                    active_col,
                    &master_name,
                    master_accent,
                    pro,
                    &p,
                    cx,
                ));
            }
        }

        if active_channels.is_empty() && !self.mini_show_empty {
            list = list.child(
                div()
                    .w_full()
                    .py(px(28.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_secondary)
                            .child(format!("No channels routed to {master_name}")),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("Show unassigned strips below to route audio here."),
                    ),
            );
        }

        if empty_count > 0 {
            let showing = self.mini_show_empty;
            let toggle_label = if showing {
                format!("Hide empty ({empty_count})")
            } else {
                format!("Show empty ({empty_count})")
            };
            list = list.child(
                div()
                    .w_full()
                    .pt(px(8.0))
                    .pb(px(4.0))
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("mini-toggle-empty")
                            .h(px(26.0))
                            .px(px(10.0))
                            .rounded(px(RADIUS_PILL))
                            .bg(alpha(p.bg_surface, 0.75))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_muted)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.bg_hover).text_color(p.text_secondary))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.toggle_mini_show_empty(cx);
                            }))
                            .child(icon(
                                if showing { EYE_OFF } else { EYE },
                                11.5,
                                p.text_muted,
                            ))
                            .child(toggle_label),
                    ),
            );
        }

        let master_readout = if pro {
            format_db(master_gain)
        } else {
            format_percent(master_gain)
        };
        let master_meter =
            self.meter_cache
                .live_meter(MeterKey::MiniMaster, master_meter_src, false, cx);

        let footer = div()
            .flex_none()
            .px(px(14.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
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
                            .gap(px(7.0))
                            .child(icon(master_icon, 14.0, master_accent))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child(format!("{master_name} Master")),
                            ),
                    )
                    .child(div().w(px(92.0)).child(master_meter)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().child(slider(
                        "mini-master-fdr",
                        false,
                        gain_db_to_ratio(master_gain),
                        if master_muted {
                            alpha(p.text_muted, 0.55)
                        } else {
                            alpha(master_accent, 0.78)
                        },
                        &p,
                        cx,
                        move |view, input, cx| view.mix_header_slider_input(active_col, input, cx),
                    )))
                    .child(
                        div()
                            .w(px(54.0))
                            .text_right()
                            .text_size(px(TEXT_CAPTION))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if master_muted {
                                p.text_muted
                            } else {
                                p.text_primary
                            })
                            .child(master_readout),
                    )
                    .child(
                        icon_button(
                            "mini-master-mute",
                            if master_muted { VOLUME_MUTED } else { VOLUME },
                            if master_muted {
                                p.danger
                            } else {
                                p.text_secondary
                            },
                            &p,
                        )
                        .size(px(26.0))
                        .rounded(px(RADIUS_CONTROL - 1.0))
                        .when(master_muted, |d| d.bg(alpha(p.danger, 0.16)))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_mix_header_mute(active_col, cx)
                        })),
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

    #[allow(clippy::too_many_arguments)]
    fn render_mini_row(
        &self,
        ch: &ChannelState,
        col: MixColumnId,
        mix_name: &str,
        accent: Hsla,
        pro: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = ch.id;
        let routed = ch.is_routed_to_mix(col);
        let gain = ch.mix_gain_db(col);
        let muted = ch.is_muted_in_mix(col);
        let readout = if pro {
            format_db(gain)
        } else {
            format_percent(gain)
        };
        let meter = self.meter_cache.live_meter(
            MeterKey::ChannelMini(id),
            MeterSource::Channel(id),
            false,
            cx,
        );

        // Compact single-line hairline row for unrouted strips (e.g. Mic 1 on A1, or revealed
        // empty placeholders) so active faders fit cleanly without pushing channels off-screen.
        if !routed {
            return div()
                .id(ElementId::Name(format!("mini-row-{}", id.0).into()))
                .w_full()
                .h(px(40.0))
                .px(px(4.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .child(channel_avatar(ch, 24.0, p))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child(ch.name.clone()),
                )
                .child(div().w(px(46.0)).opacity(0.65).child(meter))
                .child(
                    div()
                        .id(ElementId::Name(format!("mini-route-{}", id.0).into()))
                        .flex_none()
                        .h(px(24.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .rounded(px(RADIUS_CONTROL - 1.0))
                        .bg(p.bg_surface)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.set_channel_mix_routed(id, col, true, cx)
                        }))
                        .child(icon(PLUS, 10.5, p.text_muted))
                        .child(mix_name.to_owned()),
                );
        }

        div()
            .id(ElementId::Name(format!("mini-row-{}", id.0).into()))
            .w_full()
            .px(px(4.0))
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(7.0))
            .border_b_1()
            .border_color(p.border_subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(channel_avatar(ch, 26.0, p))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if muted { p.text_muted } else { p.text_primary })
                            .child(ch.name.clone()),
                    )
                    .child(div().w(px(52.0)).child(meter))
                    .child(
                        div()
                            .w(px(50.0))
                            .text_right()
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
                        .when(muted, |d| d.bg(alpha(p.danger, 0.16)))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_channel_mix_mute(id, col, cx)
                        })),
                    ),
            )
            .child(slider(
                ElementId::Name(format!("mini-fdr-{}", id.0).into()),
                false,
                gain_db_to_ratio(gain),
                if muted {
                    alpha(p.text_muted, 0.50)
                } else {
                    alpha(accent, 0.76)
                },
                p,
                cx,
                move |view, input, cx| view.channel_mix_slider_input(id, col, input, cx),
            ))
    }

    fn render_mini_rec_pill(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let rec = self.recorder.is_recording;
        div()
            .id("mini-rec-btn")
            .flex_none()
            .h(px(26.0))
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
                    let fg = ink_on(p.danger);
                    d.bg(p.danger)
                        .text_color(fg)
                        .child(icon(STOP_SQUARE, 11.0, fg))
                        .child(format_duration_ms(self.recorder.elapsed_ms))
                } else {
                    d.bg(p.bg_surface)
                        .text_color(p.text_secondary)
                        .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                        .child(icon(RECORD_DOT, 11.5, p.danger))
                        .child("Rec")
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, _, cx| view.toggle_recording(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::ChannelConfig;

    #[test]
    fn mini_empty_placeholder_hides_unconfigured_unrouted_strips_only() {
        let mut empty_hw = ChannelState::from_config(
            ChannelConfig {
                name: "HW Input 2".into(),
                kind: ChannelKind::Aux,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::None),
            },
            0,
        );
        empty_hw.route_to_monitor = false;
        assert!(is_mini_empty_placeholder(&empty_hw, MixColumnId::Monitor));

        // Routed virtual channel with AudioSource::None (e.g. VAIO 3) stays visible.
        let mut routed_vaio = empty_hw.clone();
        routed_vaio.route_to_monitor = true;
        assert!(!is_mini_empty_placeholder(
            &routed_vaio,
            MixColumnId::Monitor
        ));

        // Configured hardware mic not routed to A1 still stays visible (compact 1-line row).
        let mut mic = ChannelState::from_config(
            ChannelConfig {
                name: "Mic 1".into(),
                kind: ChannelKind::Mic,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::InputDevice {
                    device_id: "mic-1".into(),
                }),
            },
            1,
        );
        mic.route_to_monitor = false;
        assert!(!is_mini_empty_placeholder(&mic, MixColumnId::Monitor));
    }
}
