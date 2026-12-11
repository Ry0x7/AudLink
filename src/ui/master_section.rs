//! Sleek single-row Apple-Pro bottom Master Dock (~70px tall):
//! My Mix (device + Hearing: My Mix|Stream|Both + optional Out: IEM|Speakers|Both),
//! Stream Mix (device + Discord Echo Warning pill + fader/meter), live 32-band mini
//! Master Spectrum, compact Rec pill, and opt-in Voicemeeter A2–B2 popover trigger.

use std::rc::Rc;

use gpui::{div, prelude::*, px, Context, Div, ElementId, FontWeight, Hsla, MouseButton};

use crate::domain::models::{AudioDirection, AuditionMode, BananaBus, DualOutputMode};
use crate::ui::controls::{icon_button, segmented_compact, slider, ViewAction};
use crate::ui::icons::{
    icon, ALERT_TRIANGLE, BROADCAST, CHEVRON_DOWN, HEADPHONES, IEM_EARPHONE, RECORD_DOT, SLIDERS,
    STOP_SQUARE, VOLUME, VOLUME_MUTED,
};
use crate::ui::meter_bar::horizontal_meter;
use crate::ui::mixer_view::MixerView;
use crate::ui::overlays::{PopoverKind, ToastKind};
use crate::ui::spectrum_view::render_spectrum_bars;
use crate::ui::theme::{
    alpha, device_display_name, format_db, format_duration_ms, format_percent, gain_db_to_ratio,
    tabular_nums, Palette, RADIUS_CONTROL, RADIUS_PILL,
};

fn bus_tag(bus: BananaBus) -> &'static str {
    match bus {
        BananaBus::A1 => "a1",
        BananaBus::A2 => "a2",
        BananaBus::A3 => "a3",
        BananaBus::B1 => "b1",
        BananaBus::B2 => "b2",
    }
}

fn dock_separator(p: &Palette) -> Div {
    div().flex_none().w(px(1.0)).h(px(40.0)).bg(p.hairline)
}

impl MixerView {
    pub(crate) fn dock_device_pill(
        &self,
        bus: BananaBus,
        min_width_px: f32,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let outputs = self.devices_in(AudioDirection::Output);
        let name = device_display_name(
            self.state.master.bus(bus).output_device_id.as_deref(),
            &outputs,
            "System default",
        );
        Self::popover_opener(
            div()
                .id(ElementId::Name(format!("dock-dev-{}", bus_tag(bus)).into()))
                .flex_1()
                .min_w(px(min_width_px))
                .h(px(24.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .rounded(px(RADIUS_CONTROL - 1.0))
                .bg(p.inset)
                .border_1()
                .border_color(p.subtle)
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(p.ink2)
                        .child(name),
                )
                .child(icon(CHEVRON_DOWN, 11.0, p.ink3)),
            PopoverKind::OutputDevice(bus),
            cx,
        )
    }

    /// Compact `[slider][readout][mute]` row shared by master buses and the Voicemeeter popover.
    pub(crate) fn bus_fader_row(
        &self,
        bus: BananaBus,
        accent: Hsla,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let state = self.state.master.bus(bus);
        let (gain, muted) = (state.gain_db, state.muted);
        let tag = bus_tag(bus);
        let readout = if self.is_pro() {
            format_db(gain)
        } else {
            format_percent(gain)
        };
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(div().flex_1().min_w(px(64.0)).child(slider(
                ElementId::Name(format!("dock-fdr-{tag}").into()),
                false,
                gain_db_to_ratio(gain),
                if muted { p.ink3 } else { accent },
                p,
                cx,
                move |view, input, cx| view.bus_slider_input(bus, input, cx),
            )))
            .child(
                div()
                    .id(ElementId::Name(format!("dock-val-{tag}").into()))
                    .w(px(48.0))
                    .flex_none()
                    .text_right()
                    .text_size(px(11.5))
                    .font_features(tabular_nums())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if muted { p.ink3 } else { p.ink })
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| view.set_bus_gain(bus, 0.0, cx)))
                    .child(readout),
            )
            .child(
                icon_button(
                    ElementId::Name(format!("dock-mute-{tag}").into()),
                    if muted { VOLUME_MUTED } else { VOLUME },
                    if muted { p.red } else { p.ink2 },
                    p,
                )
                .size(px(24.0))
                .when(muted, |d| d.bg(alpha(p.red, 0.14)))
                .on_click(cx.listener(move |view, _, _, cx| view.toggle_bus_mute(bus, cx))),
            )
    }

    pub(crate) fn render_dock(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let vm = self.is_voicemeeter();
        let audition = self.state.master.effective_audition_mode();
        let dual_mode = self.state.master.dual_output_mode;
        let has_speakers = self.has_secondary_speakers();
        let echo_risk = self.monitor_and_stream_share_device();

        let hear_my_mix: ViewAction =
            Rc::new(|v, cx| v.set_audition_mode(AuditionMode::Monitor, cx));
        let hear_stream: ViewAction =
            Rc::new(|v, cx| v.set_audition_mode(AuditionMode::Stream, cx));
        let hear_both: ViewAction = Rc::new(|v, cx| v.set_audition_mode(AuditionMode::Both, cx));

        let out_primary: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Primary, cx));
        let out_secondary: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Secondary, cx));
        let out_both: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Both, cx));

        // 1. My Mix section (Output device + Hearing: My Mix|Stream|Both + optional Dual Out toggle)
        let my_mix_label = if vm { "My Mix · A1" } else { "My Mix" };
        let my_mix_icon = if has_speakers {
            IEM_EARPHONE
        } else {
            HEADPHONES
        };

        let my_mix_section = div()
            .flex_1()
            .min_w(px(300.0))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(icon(my_mix_icon, 16.0, p.blue))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.ink)
                            .child(my_mix_label),
                    )
                    .child(self.dock_device_pill(BananaBus::A1, 156.0, &p, cx))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(p.ink3)
                                    .child("Hearing"),
                            )
                            .child(segmented_compact(
                                "dock-audition",
                                vec![
                                    (
                                        "My Mix".into(),
                                        audition == AuditionMode::Monitor,
                                        hear_my_mix,
                                    ),
                                    (
                                        "Stream".into(),
                                        audition == AuditionMode::Stream,
                                        hear_stream,
                                    ),
                                    ("Both".into(), audition == AuditionMode::Both, hear_both),
                                ],
                                &p,
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.bus_fader_row(BananaBus::A1, p.blue, &p, cx))
                    .when(has_speakers, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(div().text_size(px(10.5)).text_color(p.ink3).child("Out"))
                                .child(segmented_compact(
                                    "dock-dual-out",
                                    vec![
                                        (
                                            "IEM".into(),
                                            dual_mode == DualOutputMode::Primary,
                                            out_primary,
                                        ),
                                        (
                                            "Speakers".into(),
                                            dual_mode == DualOutputMode::Secondary,
                                            out_secondary,
                                        ),
                                        (
                                            "Both".into(),
                                            dual_mode == DualOutputMode::Both,
                                            out_both,
                                        ),
                                    ],
                                    &p,
                                    cx,
                                )),
                        )
                    }),
            );

        // 2. Stream Mix section (Output device + Discord Echo Warning pill + fader & meter)
        let stream_label = if vm { "Stream · B1" } else { "Stream Mix" };
        let echo_badge = echo_risk.then(|| {
            div()
                .id("dock-echo-warn")
                .flex_none()
                .h(px(22.0))
                .px(px(7.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .rounded(px(RADIUS_PILL))
                .bg(alpha(p.amber, 0.16))
                .border_1()
                .border_color(alpha(p.amber, 0.45))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.amber)
                .cursor_pointer()
                .hover(|s| s.bg(alpha(p.amber, 0.24)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|view, _, _, cx| {
                    view.push_toast(
                        "Echo risk: Stream Mix & My Mix share the same output device. Pick a virtual device for Stream Mix to avoid Discord screenshare echo.",
                        ToastKind::Info,
                        cx,
                    );
                }))
                .child(icon(ALERT_TRIANGLE, 11.5, p.amber))
                .child("Echo")
        });

        let stream_section = div()
            .flex_1()
            .min_w(px(240.0))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(icon(BROADCAST, 16.0, p.mint))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.ink)
                            .child(stream_label),
                    )
                    .child(self.dock_device_pill(BananaBus::B1, 156.0, &p, cx))
                    .children(echo_badge),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.bus_fader_row(BananaBus::B1, p.mint, &p, cx))
                    .child(
                        div()
                            .w(px(48.0))
                            .flex_none()
                            .child(horizontal_meter(self.meters.stream_master, &p)),
                    ),
            );

        // 3. Live Mini 32-Band Master Spectrum
        let spec_accent = match audition {
            AuditionMode::Monitor => p.blue,
            AuditionMode::Stream => p.mint,
            AuditionMode::Both => p.blue,
        };
        let spectrum_box = div()
            .flex_none()
            .w(px(112.0))
            .h(px(44.0))
            .px(px(6.0))
            .py(px(4.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.inset)
            .border_1()
            .border_color(p.subtle)
            .flex()
            .items_end()
            .child(render_spectrum_bars(
                &self.meters.master_spectrum,
                spec_accent,
                &p,
                34.0,
                true,
            ));

        // 4. Right Controls: Compact Rec pill + opt-in Voicemeeter A2–B2 popover button
        let rec = self.recorder.is_recording;
        let rec_pill = div()
            .id("rec-toggle")
            .flex_none()
            .h(px(30.0))
            .px(px(11.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .rounded(px(RADIUS_PILL))
            .text_size(px(11.5))
            .font_features(tabular_nums())
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .map(|d| {
                if rec {
                    d.bg(p.red)
                        .text_color(p.white)
                        .child(icon(STOP_SQUARE, 14.0, p.white))
                        .child(format_duration_ms(self.recorder.elapsed_ms))
                } else {
                    d.bg(p.elevated)
                        .border_1()
                        .border_color(p.hairline)
                        .text_color(p.ink)
                        .hover(|s| s.bg(p.hover))
                        .child(icon(RECORD_DOT, 14.0, p.red))
                        .child("Rec")
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, _, cx| view.toggle_recording(cx)));

        let vm_outputs_btn = vm.then(|| {
            Self::popover_opener(
                div()
                    .id("dock-vm-outputs")
                    .flex_none()
                    .h(px(30.0))
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(p.elevated)
                    .border_1()
                    .border_color(p.hairline)
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.ink)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .child(icon(SLIDERS, 16.0, p.blue))
                    .child("A2–B2"),
                PopoverKind::VoicemeeterOutputs,
                cx,
            )
        });

        let right_controls = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(rec_pill)
            .children(vm_outputs_btn);

        div()
            .flex_none()
            .w_full()
            .min_h(px(70.0))
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .bg(p.titlebar)
            .border_t_1()
            .border_color(p.hairline)
            .child(my_mix_section)
            .child(dock_separator(&p))
            .child(stream_section)
            .child(dock_separator(&p))
            .child(spectrum_box)
            .child(right_controls)
    }
}
