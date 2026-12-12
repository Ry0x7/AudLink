//! Console Master Outputs:
//! - Vertical Console -> Right-side Master Bus Rack (`render_vertical_master_rack`) with vertical
//!   hardware faders, tall stereo VU meters, click-to-listen headers, output pickers, live 60 Hz
//!   Master Spectrum, Hearing/Dual-Out, and Rec.
//! - Horizontal Console -> Slim Bottom Master Bar (`render_dock`) with compact horizontal output
//!   cards, hardware faders, live meters, Hearing/Dual-Out, spectrum, and Rec.

use std::rc::Rc;

use gpui::{div, prelude::*, px, Context, Div, ElementId, FontWeight, Hsla, MouseButton};

use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, AuditionMode, AuditionTarget, BananaBus, DualOutputMode,
    MixColumnId, OutputBus,
};
use crate::ui::components::controls::{
    console_fader, icon_button, icon_button_raw, segmented_compact, SliderInput, ViewAction,
};
use crate::ui::components::live_meters::{MeterKey, MeterSource};
use crate::ui::design::icons::{
    icon, ALERT_TRIANGLE, BROADCAST, CHEVRON_DOWN, HEADPHONES, IEM_EARPHONE, MORE, PLUS,
    RECORD_DOT, SLIDERS, STOP_SQUARE, VOLUME, VOLUME_MUTED,
};
use crate::ui::design::theme::{alpha, parse_hex_color, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION};
use crate::ui::model::{
    device_display_name, format_db, format_duration_ms, format_percent, gain_db_to_ratio,
};
use crate::ui::overlays::popovers::{MatrixMixTarget, PopoverKind, ToastKind};
use crate::ui::state::MixerView;

fn dock_separator(p: &Palette) -> Div {
    div().flex_none().w(px(1.0)).h(px(38.0)).bg(p.border_subtle)
}

struct MixOutputMeta {
    tag: String,
    label: String,
    glyph: gpui::assets::IconName,
    accent: Hsla,
    device_name: String,
    device_popover: PopoverKind,
    menu_target: MatrixMixTarget,
    gain_db: f32,
    muted: bool,
    listened: bool,
    dock_meter_key: MeterKey,
    rack_meter_key: MeterKey,
    meter_src: MeterSource,
    show_echo: bool,
}

impl MixerView {
    fn resolve_mix_output_meta(
        &self,
        col: MixColumnId,
        outputs: &[AudioDeviceInfo],
        audition_target: AuditionTarget,
        echo_risk: bool,
        p: &Palette,
    ) -> MixOutputMeta {
        let my_mix_icon = if self.has_secondary_speakers() {
            IEM_EARPHONE
        } else {
            HEADPHONES
        };

        match col {
            MixColumnId::Monitor => {
                let bus = self.state.master.bus(BananaBus::A1);
                MixOutputMeta {
                    tag: "mon".to_owned(),
                    label: self.state.master.monitor_display_name().to_owned(),
                    glyph: my_mix_icon,
                    accent: p.accent,
                    device_name: device_display_name(
                        bus.output_device_id.as_deref(),
                        outputs,
                        "System default",
                    ),
                    device_popover: PopoverKind::OutputDevice(BananaBus::A1),
                    menu_target: MatrixMixTarget::Monitor,
                    gain_db: bus.gain_db,
                    muted: bus.muted,
                    listened: matches!(
                        audition_target,
                        AuditionTarget::Monitor | AuditionTarget::Both
                    ),
                    dock_meter_key: MeterKey::DockBus(OutputBus::Monitor),
                    rack_meter_key: MeterKey::RackBus(OutputBus::Monitor),
                    meter_src: MeterSource::MonitorMaster,
                    show_echo: false,
                }
            }
            MixColumnId::Stream => {
                let bus = self.state.master.bus(BananaBus::B1);
                MixOutputMeta {
                    tag: "str".to_owned(),
                    label: self.state.master.stream_display_name().to_owned(),
                    glyph: BROADCAST,
                    accent: p.success,
                    device_name: device_display_name(
                        bus.output_device_id.as_deref(),
                        outputs,
                        "System default",
                    ),
                    device_popover: PopoverKind::OutputDevice(BananaBus::B1),
                    menu_target: MatrixMixTarget::Stream,
                    gain_db: bus.gain_db,
                    muted: bus.muted,
                    listened: matches!(
                        audition_target,
                        AuditionTarget::Stream | AuditionTarget::Both
                    ),
                    dock_meter_key: MeterKey::DockBus(OutputBus::Stream),
                    rack_meter_key: MeterKey::RackBus(OutputBus::Stream),
                    meter_src: MeterSource::StreamMaster,
                    show_echo: echo_risk,
                }
            }
            MixColumnId::Custom { id } => {
                let mix = self.state.custom_mixes.iter().find(|m| m.id == id);
                MixOutputMeta {
                    tag: id.to_string(),
                    label: mix.map_or_else(|| "Custom Mix".to_owned(), |m| m.name.clone()),
                    glyph: SLIDERS,
                    accent: mix
                        .map(|m| parse_hex_color(&m.color_accent, p.accent))
                        .unwrap_or(p.accent),
                    device_name: device_display_name(
                        mix.and_then(|m| m.output_device_id.as_deref()),
                        outputs,
                        "System default",
                    ),
                    device_popover: PopoverKind::CustomMixOutputDevice(id),
                    menu_target: MatrixMixTarget::Custom(id),
                    gain_db: mix.map_or(0.0, |m| m.gain_db),
                    muted: mix.is_some_and(|m| m.muted),
                    listened: audition_target == AuditionTarget::Custom { id },
                    dock_meter_key: MeterKey::DockCustomMix(id),
                    rack_meter_key: MeterKey::RackCustomMix(id),
                    meter_src: MeterSource::CustomMix(id),
                    show_echo: false,
                }
            }
        }
    }

    // =========================================================================
    // Vertical Console: Right-Side Master Bus Rack
    // =========================================================================

    fn render_rack_mix_strip(
        &self,
        col: MixColumnId,
        outputs: &[AudioDeviceInfo],
        audition_target: AuditionTarget,
        echo_risk: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let meta = self.resolve_mix_output_meta(col, outputs, audition_target, echo_risk, p);
        let tag = meta.tag;
        let readout = if self.is_pro() {
            format_db(meta.gain_db)
        } else {
            format_percent(meta.gain_db)
        };
        let live_v_meter =
            self.meter_cache
                .live_meter(meta.rack_meter_key, meta.meter_src, true, cx);

        let fader_fill = if meta.muted {
            alpha(p.danger, 0.55)
        } else {
            meta.accent
        };
        let notch_color = if meta.muted { p.danger } else { meta.accent };

        let listen_header = div()
            .id(ElementId::Name(format!("rack-mix-hdr-{tag}").into()))
            .flex_1()
            .min_w(px(0.0))
            .h(px(22.0))
            .px(px(3.0))
            .flex()
            .items_center()
            .gap(px(3.0))
            .rounded(px(RADIUS_CONTROL - 1.0))
            .bg(if meta.listened {
                alpha(p.success, 0.16)
            } else {
                gpui::transparent_black()
            })
            .cursor_pointer()
            .hover(|s| s.bg(p.bg_hover))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| view.audition_mix_column(col, cx)))
            .child(icon(meta.glyph, 11.5, meta.accent))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary)
                    .child(meta.label),
            );

        let menu_btn = Self::popover_opener(
            icon_button_raw(
                ElementId::Name(format!("rack-mix-menu-{tag}").into()),
                MORE,
                p.text_muted,
                p,
            )
            .size(px(18.0)),
            PopoverKind::MixMenu(meta.menu_target),
            cx,
        );

        let echo_btn = meta.show_echo.then(|| {
            div()
                .id("rack-echo-warn")
                .w_full()
                .h(px(18.0))
                .px(px(5.0))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .rounded(px(RADIUS_PILL))
                .bg(alpha(p.warn, 0.16))
                .text_size(px(9.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.warn)
                .cursor_pointer()
                .hover(|s| s.bg(alpha(p.warn, 0.24)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|view, _, _, cx| {
                    view.push_toast(
                        "Echo risk: Stream Mix & My Mix share the same output device. Pick a virtual device for Stream Mix to avoid Discord screenshare echo.",
                        ToastKind::Info,
                        cx,
                    );
                }))
                .child(icon(ALERT_TRIANGLE, 10.0, p.warn))
                .child("Echo")
        });

        let device_pill = Self::popover_opener(
            div()
                .id(ElementId::Name(format!("rack-mix-dev-{tag}").into()))
                .w_full()
                .h(px(22.0))
                .px(px(5.0))
                .flex()
                .items_center()
                .gap(px(3.0))
                .rounded(px(RADIUS_CONTROL - 1.0))
                .bg(p.bg_inset)
                .border_1()
                .border_color(p.border_subtle)
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover).border_color(p.border_default))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(9.5))
                        .text_color(p.text_secondary)
                        .child(meta.device_name),
                )
                .child(icon(CHEVRON_DOWN, 9.5, p.text_muted)),
            meta.device_popover,
            cx,
        );

        let meter_bezel = div()
            .flex_none()
            .h_full()
            .px(px(3.0))
            .py(px(4.0))
            .rounded(px(4.0))
            .bg(p.bg_canvas)
            .border_1()
            .border_color(p.border_subtle)
            .child(live_v_meter);

        let fader_well = div()
            .flex_1()
            .min_h(px(120.0))
            .w_full()
            .px(px(6.0))
            .py(px(8.0))
            .rounded(px(RADIUS_CONTROL + 1.0))
            .bg(p.bg_inset)
            .border_1()
            .border_color(p.border_subtle)
            .flex()
            .flex_row()
            .items_stretch()
            .justify_center()
            .gap(px(8.0))
            .child(div().h_full().child(console_fader(
                ElementId::Name(format!("rack-mix-fdr-{tag}").into()),
                true,
                gain_db_to_ratio(meta.gain_db),
                gain_db_to_ratio(0.0),
                fader_fill,
                notch_color,
                p,
                cx,
                move |view, input, cx| view.mix_header_slider_input(col, input, cx),
            )))
            .child(meter_bezel);

        let mute_btn = div()
            .id(ElementId::Name(format!("rack-mix-mute-{tag}").into()))
            .w_full()
            .h(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(if meta.muted {
                p.muted_surface
            } else {
                p.bg_elevated
            })
            .border_1()
            .border_color(if meta.muted {
                p.muted_border
            } else {
                p.border_subtle
            })
            .text_size(px(10.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if meta.muted {
                p.danger
            } else {
                p.text_secondary
            })
            .cursor_pointer()
            .hover(|s| {
                s.bg(if meta.muted {
                    alpha(p.danger, 0.24)
                } else {
                    p.bg_hover
                })
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| view.toggle_mix_header_mute(col, cx)))
            .child(icon(
                if meta.muted { VOLUME_MUTED } else { VOLUME },
                12.5,
                if meta.muted {
                    p.danger
                } else {
                    p.text_secondary
                },
            ))
            .child(if meta.muted { "Muted" } else { "Mute" });

        div()
            .relative()
            .flex_1()
            .min_w(px(100.0))
            .h_full()
            .p(px(6.0))
            .rounded(px(RADIUS_CONTROL + 2.0))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if meta.listened {
                alpha(p.success, 0.55)
            } else if meta.muted {
                p.muted_border
            } else {
                p.border_subtle
            })
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .when(meta.listened, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(2.5))
                        .bg(p.success),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(listen_header)
                    .child(menu_btn),
            )
            .child(device_pill)
            .children(echo_btn)
            .child(fader_well)
            .child(
                div()
                    .id(ElementId::Name(format!("rack-mix-val-{tag}").into()))
                    .w_full()
                    .h(px(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .bg(p.bg_inset)
                    .text_size(px(10.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if meta.muted {
                        p.text_muted
                    } else {
                        p.text_primary
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.mix_header_slider_input(col, SliderInput::Reset, cx);
                    }))
                    .child(readout),
            )
            .child(mute_btn)
    }

    /// Dedicated Right-Side Master Bus Rack for Vertical Console mode.
    pub(crate) fn render_vertical_master_rack(
        &self,
        visible_mixes: &[MixColumnId],
        rack_width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette();
        let audition_target = self
            .state
            .master
            .effective_audition_target(&self.state.custom_mixes);
        let dual_mode = self.state.master.dual_output_mode;
        let has_speakers = self.has_secondary_speakers();
        let echo_risk = self.monitor_and_stream_share_device();
        let outputs = self.devices_in(AudioDirection::Output);

        let rec = self.recorder.is_recording;
        let rec_pill = div()
            .id("rack-rec-toggle")
            .flex_none()
            .h(px(24.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .rounded(px(RADIUS_PILL))
            .text_size(px(10.5))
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
                        .text_color(p.text_primary)
                        .hover(|s| s.bg(p.bg_hover))
                        .child(icon(RECORD_DOT, 11.5, p.danger))
                        .child("Rec")
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, _, cx| view.toggle_recording(cx)));

        let add_mix_btn = Self::popover_opener(
            icon_button_raw("rack-add-mix", PLUS, p.text_secondary, &p)
                .size(px(24.0))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(p.border_subtle),
            PopoverKind::AddMix,
            cx,
        );

        let rack_header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(p.text_muted)
                    .child("MASTER BUSES"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(rec_pill)
                    .child(add_mix_btn),
            );

        let mut strips_row = div()
            .id("rack-mixes-row")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(6.0))
            .when(visible_mixes.len() > 3, |d| d.overflow_x_scroll());

        for &col in visible_mixes {
            strips_row = strips_row.child(self.render_rack_mix_strip(
                col,
                &outputs,
                audition_target,
                echo_risk,
                &p,
                cx,
            ));
        }

        // Compact listening controls + full-width 60 Hz Master Spectrum footer
        let listening_label = match audition_target {
            AuditionTarget::Monitor => self.state.master.monitor_display_name().to_owned(),
            AuditionTarget::Stream => self.state.master.stream_display_name().to_owned(),
            AuditionTarget::Both => "Both".to_owned(),
            AuditionTarget::Custom { id } => self
                .state
                .custom_mixes
                .iter()
                .find(|m| m.id == id)
                .map_or_else(|| "Mix".to_owned(), |m| m.name.clone()),
        };

        let hearing_pill = Self::popover_opener(
            div()
                .id("rack-listen-mix-picker")
                .flex_1()
                .min_w(px(0.0))
                .h(px(24.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover).border_color(p.border_default))
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(p.text_muted)
                        .child("Hear"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(listening_label),
                )
                .child(icon(CHEVRON_DOWN, 10.0, p.text_secondary)),
            PopoverKind::ListeningMix,
            cx,
        );

        let both_active = audition_target == AuditionTarget::Both;
        let both_btn = div()
            .id("rack-hear-both")
            .flex_none()
            .h(px(24.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .rounded(px(RADIUS_CONTROL))
            .bg(if both_active {
                alpha(p.success, 0.16)
            } else {
                p.bg_surface
            })
            .border_1()
            .border_color(if both_active {
                alpha(p.success, 0.45)
            } else {
                p.border_subtle
            })
            .text_size(px(10.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if both_active {
                p.success
            } else {
                p.text_secondary
            })
            .cursor_pointer()
            .hover(|s| s.bg(p.bg_hover))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, _, cx| {
                let target = if view
                    .state
                    .master
                    .effective_audition_target(&view.state.custom_mixes)
                    == AuditionTarget::Both
                {
                    AuditionMode::Monitor
                } else {
                    AuditionMode::Both
                };
                view.set_audition_mode(target, cx);
            }))
            .child("Both");

        let out_primary: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Primary, cx));
        let out_secondary: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Secondary, cx));
        let out_both: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Both, cx));

        let spectrum_box = div()
            .w_full()
            .h(px(36.0))
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .border_1()
            .border_color(p.border_subtle)
            .overflow_hidden()
            .flex()
            .items_end()
            .child(self.meter_cache.master_spectrum_dock.clone());

        div()
            .flex_none()
            .w(px(rack_width))
            .h_full()
            .p(px(8.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_sidebar)
            .border_1()
            .border_color(p.border_default)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(rack_header)
            .child(strips_row)
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(p.border_subtle)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(hearing_pill)
                            .child(both_btn),
                    )
                    .when(has_speakers, |d| {
                        d.child(segmented_compact(
                            "rack-dual-out",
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
                                ("Both".into(), dual_mode == DualOutputMode::Both, out_both),
                            ],
                            &p,
                            cx,
                        ))
                    })
                    .child(spectrum_box),
            )
    }

    // =========================================================================
    // Horizontal Console: Slim Bottom Master Bar
    // =========================================================================

    fn render_dock_mix_strip(
        &self,
        col: MixColumnId,
        outputs: &[AudioDeviceInfo],
        audition_target: AuditionTarget,
        echo_risk: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let meta = self.resolve_mix_output_meta(col, outputs, audition_target, echo_risk, p);
        let tag = meta.tag;
        let readout = if self.is_pro() {
            format_db(meta.gain_db)
        } else {
            format_percent(meta.gain_db)
        };
        let live_meter =
            self.meter_cache
                .live_meter(meta.dock_meter_key, meta.meter_src, false, cx);

        let fader_fill = if meta.muted {
            alpha(p.danger, 0.55)
        } else {
            meta.accent
        };
        let notch_color = if meta.muted { p.danger } else { meta.accent };

        let echo_badge = meta.show_echo.then(|| {
            div()
                .id("dock-echo-warn")
                .flex_none()
                .h(px(19.0))
                .px(px(5.0))
                .flex()
                .items_center()
                .gap(px(3.0))
                .rounded(px(RADIUS_PILL))
                .bg(alpha(p.warn, 0.16))
                .text_size(px(9.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.warn)
                .cursor_pointer()
                .hover(|s| s.bg(alpha(p.warn, 0.24)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|view, _, _, cx| {
                    view.push_toast(
                        "Echo risk: Stream Mix & My Mix share the same output device. Pick a virtual device for Stream Mix to avoid Discord screenshare echo.",
                        ToastKind::Info,
                        cx,
                    );
                }))
                .child(icon(ALERT_TRIANGLE, 10.0, p.warn))
                .child("Echo")
        });

        let device_pill = Self::popover_opener(
            div()
                .id(ElementId::Name(format!("dock-mix-dev-{tag}").into()))
                .flex_1()
                .min_w(px(64.0))
                .h(px(20.0))
                .px(px(6.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .rounded(px(RADIUS_CONTROL - 1.0))
                .bg(p.bg_inset)
                .border_1()
                .border_color(p.border_subtle)
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover).border_color(p.border_default))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child(meta.device_name),
                )
                .child(icon(CHEVRON_DOWN, 10.0, p.text_muted)),
            meta.device_popover,
            cx,
        );

        let listen_btn = div()
            .id(ElementId::Name(format!("dock-mix-hdr-{tag}").into()))
            .flex_none()
            .max_w(px(110.0))
            .h(px(20.0))
            .px(px(5.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .rounded(px(RADIUS_CONTROL - 1.0))
            .bg(if meta.listened {
                alpha(p.success, 0.14)
            } else {
                gpui::transparent_black()
            })
            .cursor_pointer()
            .hover(|s| s.bg(p.bg_hover))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| view.audition_mix_column(col, cx)))
            .child(icon(meta.glyph, 13.0, meta.accent))
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_primary)
                    .child(meta.label),
            );

        let menu_btn = Self::popover_opener(
            icon_button_raw(
                ElementId::Name(format!("dock-mix-menu-{tag}").into()),
                MORE,
                p.text_muted,
                p,
            )
            .size(px(18.0)),
            PopoverKind::MixMenu(meta.menu_target),
            cx,
        );

        div()
            .relative()
            .flex_1()
            .min_w(px(214.0))
            .px(px(9.0))
            .py(px(5.0))
            .rounded(px(RADIUS_CONTROL + 1.0))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if meta.listened {
                alpha(p.success, 0.50)
            } else if meta.muted {
                p.muted_border
            } else {
                p.border_subtle
            })
            .overflow_hidden()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(listen_btn)
                    .child(device_pill)
                    .children(echo_badge)
                    .child(menu_btn),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().flex_1().min_w(px(64.0)).child(console_fader(
                        ElementId::Name(format!("dock-mix-fdr-{tag}").into()),
                        false,
                        gain_db_to_ratio(meta.gain_db),
                        gain_db_to_ratio(0.0),
                        fader_fill,
                        notch_color,
                        p,
                        cx,
                        move |view, input, cx| view.mix_header_slider_input(col, input, cx),
                    )))
                    .child(
                        div()
                            .id(ElementId::Name(format!("dock-mix-val-{tag}").into()))
                            .w(px(44.0))
                            .flex_none()
                            .text_right()
                            .text_size(px(11.0))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if meta.muted {
                                p.text_muted
                            } else {
                                p.text_primary
                            })
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.mix_header_slider_input(col, SliderInput::Reset, cx);
                            }))
                            .child(readout),
                    )
                    .child(
                        icon_button(
                            ElementId::Name(format!("dock-mix-mute-{tag}").into()),
                            if meta.muted { VOLUME_MUTED } else { VOLUME },
                            if meta.muted {
                                p.danger
                            } else {
                                p.text_secondary
                            },
                            p,
                        )
                        .size(px(22.0))
                        .when(meta.muted, |d| d.bg(alpha(p.danger, 0.16)))
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.toggle_mix_header_mute(col, cx)),
                        ),
                    )
                    .child(div().w(px(38.0)).flex_none().child(live_meter)),
            )
            .when(meta.listened, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(2.0))
                        .bg(p.success),
                )
            })
    }

    /// Slim single-tier Bottom Master Bar used by Horizontal Console mode.
    pub(crate) fn render_dock(&self, cx: &mut Context<Self>) -> Div {
        let p = self.palette();
        let audition_target = self
            .state
            .master
            .effective_audition_target(&self.state.custom_mixes);
        let dual_mode = self.state.master.dual_output_mode;
        let has_speakers = self.has_secondary_speakers();
        let echo_risk = self.monitor_and_stream_share_device();
        let visible_mixes = self.state.ordered_visible_mix_columns();
        let outputs = self.devices_in(AudioDirection::Output);

        let mut mixes_row = div()
            .id("dock-mixes-row")
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .overflow_x_scroll();

        for &col in &visible_mixes {
            mixes_row = mixes_row.child(self.render_dock_mix_strip(
                col,
                &outputs,
                audition_target,
                echo_risk,
                &p,
                cx,
            ));
        }

        let add_mix_btn = Self::popover_opener(
            div()
                .id("dock-add-mix")
                .flex_none()
                .w(px(28.0))
                .h(px(48.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover).border_color(p.border_default))
                .child(icon(PLUS, 15.0, p.text_secondary)),
            PopoverKind::AddMix,
            cx,
        );
        mixes_row = mixes_row.child(add_mix_btn);

        let listening_label = match audition_target {
            AuditionTarget::Monitor => self.state.master.monitor_display_name().to_owned(),
            AuditionTarget::Stream => self.state.master.stream_display_name().to_owned(),
            AuditionTarget::Both => "Both".to_owned(),
            AuditionTarget::Custom { id } => self
                .state
                .custom_mixes
                .iter()
                .find(|m| m.id == id)
                .map_or_else(|| "Mix".to_owned(), |m| m.name.clone()),
        };
        let hearing_pill = Self::popover_opener(
            div()
                .id("dock-listen-mix-picker")
                .h(px(22.0))
                .px(px(7.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(p.border_subtle)
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover).border_color(p.border_default))
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(p.text_muted)
                        .child("Hear"),
                )
                .child(
                    div()
                        .max_w(px(68.0))
                        .truncate()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(listening_label),
                )
                .child(icon(CHEVRON_DOWN, 10.0, p.text_secondary)),
            PopoverKind::ListeningMix,
            cx,
        );

        let both_active = audition_target == AuditionTarget::Both;
        let both_btn = div()
            .id("dock-hear-both")
            .h(px(22.0))
            .px(px(7.0))
            .flex()
            .items_center()
            .rounded(px(RADIUS_CONTROL))
            .bg(if both_active {
                alpha(p.success, 0.16)
            } else {
                p.bg_elevated
            })
            .border_1()
            .border_color(if both_active {
                alpha(p.success, 0.45)
            } else {
                p.border_subtle
            })
            .text_size(px(10.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if both_active {
                p.success
            } else {
                p.text_secondary
            })
            .cursor_pointer()
            .hover(|s| s.bg(p.bg_hover))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, _, cx| {
                let target = if view
                    .state
                    .master
                    .effective_audition_target(&view.state.custom_mixes)
                    == AuditionTarget::Both
                {
                    AuditionMode::Monitor
                } else {
                    AuditionMode::Both
                };
                view.set_audition_mode(target, cx);
            }))
            .child("Both");

        let out_primary: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Primary, cx));
        let out_secondary: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Secondary, cx));
        let out_both: ViewAction =
            Rc::new(|v, cx| v.set_dual_output_mode(DualOutputMode::Both, cx));

        let listen_controls = div()
            .flex_none()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(hearing_pill)
                    .child(both_btn),
            )
            .when(has_speakers, |d| {
                d.child(segmented_compact(
                    "dock-dual-out",
                    vec![
                        (
                            "IEM".into(),
                            dual_mode == DualOutputMode::Primary,
                            out_primary,
                        ),
                        (
                            "Spk".into(),
                            dual_mode == DualOutputMode::Secondary,
                            out_secondary,
                        ),
                        ("Both".into(), dual_mode == DualOutputMode::Both, out_both),
                    ],
                    &p,
                    cx,
                ))
            });

        let spectrum_box = div()
            .flex_none()
            .w(px(116.0))
            .h(px(40.0))
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .border_1()
            .border_color(p.border_subtle)
            .overflow_hidden()
            .flex()
            .items_end()
            .child(self.meter_cache.master_spectrum_dock.clone());

        let rec = self.recorder.is_recording;
        let rec_pill = div()
            .id("rec-toggle")
            .flex_none()
            .h(px(28.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .justify_center()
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
                        .child(icon(STOP_SQUARE, 13.0, p.white))
                        .child(format_duration_ms(self.recorder.elapsed_ms))
                } else {
                    d.bg(p.bg_elevated)
                        .text_color(p.text_primary)
                        .hover(|s| s.bg(p.bg_hover))
                        .child(icon(RECORD_DOT, 13.0, p.danger))
                        .child("Rec")
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, _, cx| view.toggle_recording(cx)));

        let right_controls = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(rec_pill);

        div()
            .flex_none()
            .w_full()
            .min_h(px(66.0))
            .px(px(16.0))
            .py(px(8.0))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .bg(p.bg_sidebar)
            .border_t_1()
            .border_color(p.border_subtle)
            .child(mixes_row)
            .child(dock_separator(&p))
            .child(listen_controls)
            .child(spectrum_box)
            .child(right_controls)
    }
}
