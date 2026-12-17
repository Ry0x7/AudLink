//! Console Master Outputs:
//! - Vertical Console -> Right-side Master Bus Rack (`render_vertical_master_rack`) with vertical
//!   hardware faders, tall stereo VU meters, click-to-listen headers, output pickers, live 60 Hz
//!   Master Spectrum, Hearing/Dual-Out, and Rec.
//! - Horizontal Console -> Slim Bottom Master Bar (`render_dock`) with compact horizontal output
//!   cards, hardware faders, live meters, Hearing/Dual-Out, spectrum, and Rec.

use std::rc::Rc;

use gpui::{div, prelude::*, px, Context, Div, ElementId, FontWeight, Hsla, MouseButton, Stateful};

use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, AuditionMode, AuditionTarget, BananaBus, DualOutputMode,
    MixColumnId, MixKind, MixerState, OutputBus, MIN_GAIN_DB,
};
use crate::ui::components::controls::{
    console_fader, icon_button, icon_button_raw, segmented_compact, slider, SliderInput, ViewAction,
};
use crate::ui::components::live_meters::{MeterKey, MeterSource};
use crate::ui::design::icons::{
    icon, ALERT_TRIANGLE, BROADCAST, CHEVRON_DOWN, HEADPHONES, IEM_EARPHONE, MORE, PLUS,
    RECORD_DOT, SLIDERS, STOP_SQUARE, VOLUME, VOLUME_MUTED,
};
use crate::ui::design::theme::{alpha, ink_on, parse_hex_color, Palette};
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

fn bus_kind_badge(is_hardware: bool, p: &Palette) -> Div {
    let tint = if is_hardware { p.accent } else { p.success };
    let text_col = if is_hardware {
        p.text_accent
    } else {
        p.success
    };
    div()
        .flex_none()
        .h(px(15.0))
        .px(px(4.0))
        .flex()
        .items_center()
        .rounded(px(RADIUS_PILL))
        .bg(alpha(tint, 0.14))
        .border_1()
        .border_color(alpha(tint, 0.30))
        .text_size(px(9.0))
        .font_family(MONO_FONT_FAMILY)
        .font_features(tabular_nums())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(text_col)
        .whitespace_nowrap()
        .child(if is_hardware { "HW" } else { "VIRT" })
}

fn independent_buses_pill(id: &'static str, p: &Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(24.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .rounded(px(RADIUS_CONTROL))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .text_size(px(10.0))
        .font_family(MONO_FONT_FAMILY)
        .font_features(tabular_nums())
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.text_secondary)
        .whitespace_nowrap()
        .child(
            div()
                .size(px(5.0))
                .flex_none()
                .rounded(px(RADIUS_PILL))
                .bg(p.success),
        )
        .child("Independent Buses")
}

pub(crate) fn partition_potato_master_buses(
    state: &MixerState,
    visible_mixes: &[MixColumnId],
) -> (Vec<MixColumnId>, Vec<MixColumnId>) {
    let mut hw = Vec::new();
    let mut virt = Vec::new();
    for &col in visible_mixes {
        let is_hw = match col {
            MixColumnId::Monitor => true,
            MixColumnId::Stream => false,
            MixColumnId::Custom { id } => state
                .custom_mixes
                .iter()
                .find(|m| m.id == id)
                .is_some_and(|m| m.kind == MixKind::Hardware),
        };
        if is_hw {
            hw.push(col);
        } else {
            virt.push(col);
        }
    }
    (hw, virt)
}

pub(crate) fn custom_mix_device_label(
    output_device_id: Option<&str>,
    outputs: &[AudioDeviceInfo],
) -> String {
    match output_device_id.map(str::trim).filter(|s| !s.is_empty()) {
        None => "Select device".to_owned(),
        Some(id) => device_display_name(Some(id), outputs, "Select device"),
    }
}

fn format_compact_db(db: f32) -> String {
    if !db.is_finite() || db <= MIN_GAIN_DB + 0.05 {
        "-inf".to_owned()
    } else if db.abs() < 0.05 {
        "0.0".to_owned()
    } else if (db - db.round()).abs() < 0.05 && db.abs() >= 1.0 {
        if db > 0.0 {
            format!("+{db:.0}")
        } else {
            format!("{db:.0}")
        }
    } else if db > 0.0 {
        format!("+{db:.1}")
    } else {
        format!("{db:.1}")
    }
}

pub(crate) const fn mix_menu_target(col: MixColumnId) -> MatrixMixTarget {
    match col {
        MixColumnId::Monitor => MatrixMixTarget::Monitor,
        MixColumnId::Stream => MatrixMixTarget::Stream,
        MixColumnId::Custom { id } => MatrixMixTarget::Custom(id),
    }
}

struct MixOutputMeta {
    tag: String,
    label: String,
    glyph: gpui::assets::IconName,
    accent: Hsla,
    is_hardware: bool,
    device_name: String,
    device_assigned: bool,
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
        independent_buses: bool,
        echo_risk: bool,
        p: &Palette,
    ) -> MixOutputMeta {
        let my_mix_icon = if self.has_secondary_speakers() {
            IEM_EARPHONE
        } else {
            HEADPHONES
        };
        let menu_target = mix_menu_target(col);

        match col {
            MixColumnId::Monitor => {
                let bus = self.state.master.bus(BananaBus::A1);
                let dev_id = bus
                    .output_device_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                MixOutputMeta {
                    tag: "mon".to_owned(),
                    label: self.state.master.monitor_display_name().to_owned(),
                    glyph: my_mix_icon,
                    accent: p.accent,
                    is_hardware: true,
                    device_name: device_display_name(dev_id, outputs, "System default"),
                    device_assigned: dev_id.is_some(),
                    device_popover: PopoverKind::OutputDevice(BananaBus::A1),
                    menu_target,
                    gain_db: bus.gain_db,
                    muted: bus.muted,
                    listened: !independent_buses
                        && matches!(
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
                let dev_id = bus
                    .output_device_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                MixOutputMeta {
                    tag: "str".to_owned(),
                    label: self.state.master.stream_display_name().to_owned(),
                    glyph: BROADCAST,
                    accent: p.success,
                    is_hardware: false,
                    device_name: device_display_name(dev_id, outputs, "System default"),
                    device_assigned: dev_id.is_some(),
                    device_popover: PopoverKind::OutputDevice(BananaBus::B1),
                    menu_target,
                    gain_db: bus.gain_db,
                    muted: bus.muted,
                    listened: !independent_buses
                        && matches!(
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
                let raw_id = mix.and_then(|m| m.output_device_id.as_deref());
                MixOutputMeta {
                    tag: id.to_string(),
                    label: mix.map_or_else(|| "Custom Mix".to_owned(), |m| m.name.clone()),
                    glyph: SLIDERS,
                    accent: mix
                        .map(|m| p.tint_on_surface(parse_hex_color(&m.color_accent, p.accent)))
                        .unwrap_or(p.accent),
                    is_hardware: mix.is_some_and(|m| m.kind == MixKind::Hardware),
                    device_name: custom_mix_device_label(raw_id, outputs),
                    device_assigned: raw_id.map(str::trim).is_some_and(|s| !s.is_empty()),
                    device_popover: PopoverKind::CustomMixOutputDevice(id),
                    menu_target,
                    gain_db: mix.map_or(0.0, |m| m.gain_db),
                    muted: mix.is_some_and(|m| m.muted),
                    listened: !independent_buses
                        && audition_target == AuditionTarget::Custom { id },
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

    #[allow(clippy::too_many_arguments)]
    fn render_rack_mix_strip(
        &self,
        col: MixColumnId,
        outputs: &[AudioDeviceInfo],
        audition_target: AuditionTarget,
        independent_buses: bool,
        scroll_fixed_width: bool,
        echo_risk: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let meta = self.resolve_mix_output_meta(
            col,
            outputs,
            audition_target,
            independent_buses,
            echo_risk,
            p,
        );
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
            .when(!independent_buses, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| view.audition_mix_column(col, cx)))
            })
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
                        .text_color(
                            if matches!(col, MixColumnId::Custom { .. }) && !meta.device_assigned {
                                p.text_muted
                            } else {
                                p.text_secondary
                            },
                        )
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
            .when(scroll_fixed_width, |d| d.flex_none().w(px(108.0)))
            .when(!scroll_fixed_width, |d| d.flex_1().min_w(px(100.0)))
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
                    .child(bus_kind_badge(meta.is_hardware, p))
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

    fn render_rack_header_actions(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let rec = self.recorder.is_recording;
        let rec_pill = div()
            .id("rack-rec-toggle")
            .flex_none()
            .h(px(26.0))
            .px(px(9.0))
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
            .on_click(cx.listener(|view, _, _, cx| view.toggle_recording(cx)));

        let add_mix_btn = Self::popover_opener(
            icon_button_raw("rack-add-mix", PLUS, p.text_secondary, p)
                .size(px(26.0))
                .bg(p.bg_surface),
            PopoverKind::AddMix,
            cx,
        );

        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(rec_pill)
            .child(add_mix_btn)
    }

    fn render_potato_bus_column(
        &self,
        col: MixColumnId,
        outputs: &[AudioDeviceInfo],
        scroll_fixed_width: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let meta =
            self.resolve_mix_output_meta(col, outputs, AuditionTarget::Monitor, true, false, p);
        let tag = meta.tag;
        let bus_label = self.compact_bus_chip_label(col);
        let (accent, label_col) = if meta.is_hardware {
            let text_col = if col == MixColumnId::Monitor {
                p.text_accent
            } else {
                meta.accent
            };
            (meta.accent, text_col)
        } else {
            (p.success, p.success)
        };
        let fader_fill = if meta.muted {
            alpha(p.danger, 0.50)
        } else {
            alpha(accent, 0.78)
        };
        let live_v_meter =
            self.meter_cache
                .live_meter(meta.rack_meter_key, meta.meter_src, true, cx);

        let top_label = Self::popover_opener(
            div()
                .id(ElementId::Name(format!("potato-bus-hdr-{tag}").into()))
                .flex_none()
                .w_full()
                .h(px(24.0))
                .px(px(3.0))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .rounded(px(RADIUS_CONTROL - 1.0))
                .bg(alpha(accent, 0.12))
                .cursor_pointer()
                .hover(move |s| s.bg(alpha(accent, 0.22)))
                .child(
                    div()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(10.5))
                        .font_family(MONO_FONT_FAMILY)
                        .font_features(tabular_nums())
                        .font_weight(FontWeight::BOLD)
                        .text_color(label_col)
                        .child(bus_label),
                )
                .when(!meta.is_hardware && meta.device_assigned, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .size(px(5.0))
                            .rounded(px(RADIUS_PILL))
                            .bg(p.success),
                    )
                }),
            PopoverKind::MixMenu(meta.menu_target),
            cx,
        );

        let fader_well = div()
            .flex_1()
            .min_h(px(140.0))
            .w_full()
            .py(px(6.0))
            .rounded(px(RADIUS_CONTROL - 1.0))
            .bg(alpha(p.bg_inset, 0.45))
            .flex()
            .flex_row()
            .items_stretch()
            .justify_center()
            .gap(px(2.0))
            .child(
                div().h_full().child(
                    slider(
                        ElementId::Name(format!("potato-bus-fdr-{tag}").into()),
                        true,
                        gain_db_to_ratio(meta.gain_db),
                        fader_fill,
                        p,
                        cx,
                        move |view, input, cx| view.mix_header_slider_input(col, input, cx),
                    )
                    .w(px(18.0)),
                ),
            )
            .child(div().flex_none().h_full().py(px(4.0)).child(live_v_meter));

        let readout = div()
            .id(ElementId::Name(format!("potato-bus-val-{tag}").into()))
            .flex_none()
            .w_full()
            .h(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .bg(alpha(p.bg_inset, 0.55))
            .text_size(px(10.0))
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
            .child(format_compact_db(meta.gain_db));

        let mute_btn = div()
            .id(ElementId::Name(format!("potato-bus-mute-{tag}").into()))
            .flex_none()
            .w_full()
            .h(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_CONTROL))
            .bg(if meta.muted {
                alpha(p.danger, 0.22)
            } else {
                p.bg_elevated
            })
            .text_size(px(10.5))
            .font_family(MONO_FONT_FAMILY)
            .font_weight(FontWeight::BOLD)
            .text_color(if meta.muted {
                p.danger
            } else {
                p.text_secondary
            })
            .cursor_pointer()
            .hover(|s| {
                s.bg(if meta.muted {
                    alpha(p.danger, 0.30)
                } else {
                    p.bg_hover
                })
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| view.toggle_mix_header_mute(col, cx)))
            .child("M");

        div()
            .when(scroll_fixed_width, |d| d.flex_none().w(px(46.0)))
            .when(!scroll_fixed_width, |d| d.flex_1().min_w(px(36.0)))
            .h_full()
            .px(px(1.5))
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.0))
            .child(top_label)
            .child(fader_well)
            .child(readout)
            .child(mute_btn)
    }

    /// True 1-screen Voicemeeter Potato Master Section: uniform 3-column `HARDWARE OUT`
    /// grid above a single unified calm tray holding all 8 bus faders (`A1–A5 | B1–B3`).
    pub(crate) fn render_potato_master_section(
        &self,
        visible_mixes: &[MixColumnId],
        rack_width: f32,
        show_mini_spectrum: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette();
        let outputs = self.devices_in(AudioDirection::Output);
        let (hw_buses, virt_buses) = partition_potato_master_buses(&self.state, visible_mixes);

        let hw_header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(10.0))
                    .font_family(MONO_FONT_FAMILY)
                    .font_weight(FontWeight::BOLD)
                    .text_color(p.text_muted)
                    .child("HARDWARE OUT"),
            )
            .child(self.render_rack_header_actions(&p, cx));

        let mut hw_slots = div().flex_none().flex().flex_col().gap(px(6.0));
        for chunk in hw_buses.chunks(3) {
            let mut row = div().w_full().flex().items_center().gap(px(6.0));
            for &col in chunk {
                let meta = self.resolve_mix_output_meta(
                    col,
                    &outputs,
                    AuditionTarget::Monitor,
                    true,
                    false,
                    &p,
                );
                let bus_label = self.compact_bus_chip_label(col);
                let badge_tint = meta.accent;
                let is_monitor = col == MixColumnId::Monitor;
                let badge_text = if is_monitor {
                    p.text_accent
                } else {
                    meta.accent
                };
                let slot = Self::popover_opener(
                    div()
                        .id(ElementId::Name(
                            format!("potato-hw-slot-{}", meta.tag).into(),
                        ))
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(30.0))
                        .px(px(6.0))
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(p.bg_surface)
                        .cursor_pointer()
                        .hover(|s| s.bg(p.bg_hover))
                        .child(
                            div()
                                .flex_none()
                                .h(px(18.0))
                                .px(px(5.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.0))
                                .bg(alpha(badge_tint, 0.16))
                                .text_size(px(9.5))
                                .font_family(MONO_FONT_FAMILY)
                                .font_features(tabular_nums())
                                .font_weight(FontWeight::BOLD)
                                .text_color(badge_text)
                                .whitespace_nowrap()
                                .child(bus_label),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if !is_monitor && !meta.device_assigned {
                                    p.text_muted
                                } else {
                                    p.text_secondary
                                })
                                .child(meta.device_name),
                        )
                        .child(icon(CHEVRON_DOWN, 9.5, p.text_muted)),
                    meta.device_popover,
                    cx,
                );
                row = row.child(slot);
            }
            // Pad incomplete rows to 3 columns so A4 aligns cleanly under A1 and A5 under A2.
            for _ in chunk.len()..3 {
                row = row.child(div().flex_1().min_w(px(0.0)));
            }
            hw_slots = hw_slots.child(row);
        }

        let master_subheader = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .pt(px(2.0))
            .child(
                div()
                    .text_size(px(10.0))
                    .font_family(MONO_FONT_FAMILY)
                    .font_weight(FontWeight::BOLD)
                    .text_color(p.text_muted)
                    .child("MASTER SECTION"),
            )
            .child(
                div()
                    .text_size(px(10.0))
                    .font_family(MONO_FONT_FAMILY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.text_muted)
                    .child("A1–A5 · B1–B3"),
            );

        let scroll_buses = hw_buses.len() + virt_buses.len() > 8;
        let mut buses_row = div()
            .id("potato-buses-row")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .p(px(6.0))
            .rounded(px(RADIUS_CONTROL + 2.0))
            .bg(p.bg_surface)
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(2.5))
            .when(scroll_buses, |d| d.overflow_x_scroll());
        for &col in &hw_buses {
            buses_row =
                buses_row.child(self.render_potato_bus_column(col, &outputs, scroll_buses, &p, cx));
        }
        if !hw_buses.is_empty() && !virt_buses.is_empty() {
            buses_row = buses_row.child(
                div()
                    .flex_none()
                    .w(px(1.0))
                    .mx(px(1.0))
                    .my(px(4.0))
                    .bg(p.border_subtle),
            );
        }
        for &col in &virt_buses {
            buses_row =
                buses_row.child(self.render_potato_bus_column(col, &outputs, scroll_buses, &p, cx));
        }

        let spectrum_box = show_mini_spectrum.then(|| {
            div()
                .w_full()
                .h(px(22.0))
                .px(px(6.0))
                .rounded(px(RADIUS_CONTROL - 1.0))
                .bg(alpha(p.bg_inset, 0.65))
                .overflow_hidden()
                .flex()
                .items_end()
                .child(self.meter_cache.master_spectrum_matrix.clone())
        });

        let status_row = div()
            .w_full()
            .px(px(2.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .size(px(5.0))
                    .flex_none()
                    .rounded(px(RADIUS_PILL))
                    .bg(p.success),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(9.5))
                    .font_family(MONO_FONT_FAMILY)
                    .text_color(p.text_muted)
                    .child("Independent Buses · B1–B3 Virtual Out"),
            );

        let footer = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pt(px(6.0))
            .border_t_1()
            .border_color(p.border_subtle)
            .children(spectrum_box)
            .child(status_row);

        div()
            .flex_none()
            .w(px(rack_width))
            .h_full()
            .p(px(10.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_sidebar)
            .border_1()
            .border_color(p.border_subtle)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(hw_header)
            .when(!hw_buses.is_empty(), |d| d.child(hw_slots))
            .child(master_subheader)
            .child(buses_row)
            .child(footer)
    }

    /// Dedicated Right-Side Master Bus Rack for Vertical Console mode.
    pub(crate) fn render_vertical_master_rack(
        &self,
        visible_mixes: &[MixColumnId],
        rack_width: f32,
        show_mini_spectrum: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.state.master.voicemeeter_mode {
            return self.render_potato_master_section(
                visible_mixes,
                rack_width,
                show_mini_spectrum,
                cx,
            );
        }

        let p = self.palette();
        let audition_target = self
            .state
            .master
            .effective_audition_target(&self.state.custom_mixes);
        let dual_mode = self.state.master.dual_output_mode;
        let has_speakers = self.has_secondary_speakers();
        let echo_risk = self.monitor_and_stream_share_device();
        let outputs = self.devices_in(AudioDirection::Output);

        let header_actions = self.render_rack_header_actions(&p, cx);

        let independent_buses =
            self.state.master.voicemeeter_mode && !self.state.master.dual_output_mirror_audition;
        let scroll_fixed_width = visible_mixes.len() > 3;
        let rack_title = if self.state.master.voicemeeter_mode || visible_mixes.len() >= 5 {
            "MASTER SECTION · A1-A5 / B1-B3"
        } else {
            "MASTER BUSES"
        };

        let rack_header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::BOLD)
                    .text_color(p.text_muted)
                    .child(rack_title),
            )
            .child(header_actions);

        let mut strips_row = div()
            .id("rack-mixes-row")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(6.0))
            .when(scroll_fixed_width, |d| d.overflow_x_scroll());

        for &col in visible_mixes {
            strips_row = strips_row.child(self.render_rack_mix_strip(
                col,
                &outputs,
                audition_target,
                independent_buses,
                scroll_fixed_width,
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

        let mut rack_footer = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pt(px(6.0))
            .border_t_1()
            .border_color(p.border_subtle);
        if independent_buses {
            rack_footer =
                rack_footer.child(independent_buses_pill("rack-independent-buses", &p).w_full());
        } else {
            rack_footer = rack_footer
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
                });
        }
        rack_footer = rack_footer.child(spectrum_box);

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
            .child(rack_footer)
    }

    // =========================================================================
    // Horizontal Console: Slim Bottom Master Bar
    // =========================================================================

    #[allow(clippy::too_many_arguments)]
    fn render_dock_mix_strip(
        &self,
        col: MixColumnId,
        outputs: &[AudioDeviceInfo],
        audition_target: AuditionTarget,
        independent_buses: bool,
        scroll_fixed_width: bool,
        echo_risk: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let meta = self.resolve_mix_output_meta(
            col,
            outputs,
            audition_target,
            independent_buses,
            echo_risk,
            p,
        );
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
                        .text_color(
                            if matches!(col, MixColumnId::Custom { .. }) && !meta.device_assigned {
                                p.text_muted
                            } else {
                                p.text_secondary
                            },
                        )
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
            .when(!independent_buses, |d| {
                d.cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| view.audition_mix_column(col, cx)))
            })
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
            .when(scroll_fixed_width, |d| d.flex_none().w(px(214.0)))
            .when(!scroll_fixed_width, |d| d.flex_1().min_w(px(214.0)))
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
                    .child(bus_kind_badge(meta.is_hardware, p))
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

        let independent_buses =
            self.state.master.voicemeeter_mode && !self.state.master.dual_output_mirror_audition;
        let scroll_fixed_width = visible_mixes.len() > 3;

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
                independent_buses,
                scroll_fixed_width,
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

        let listen_controls = if independent_buses {
            div()
                .flex_none()
                .flex()
                .items_center()
                .child(independent_buses_pill("dock-independent-buses", &p).h(px(28.0)))
        } else {
            div()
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
                })
        };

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
                    let fg = ink_on(p.danger);
                    d.bg(p.danger)
                        .text_color(fg)
                        .child(icon(STOP_SQUARE, 13.0, fg))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::CustomMixState;
    use uuid::Uuid;

    fn custom_mix(id: Uuid, name: &str, kind: MixKind) -> CustomMixState {
        CustomMixState {
            id,
            name: name.into(),
            kind,
            output_device_id: None,
            gain_db: 0.0,
            muted: false,
            color_accent: "#38BDF8".into(),
        }
    }

    #[test]
    fn partition_potato_master_buses_splits_hardware_and_virtual() {
        let mut state = MixerState::empty();
        let a2 = Uuid::new_v4();
        let a3 = Uuid::new_v4();
        let a4 = Uuid::new_v4();
        let a5 = Uuid::new_v4();
        let b2 = Uuid::new_v4();
        let b3 = Uuid::new_v4();
        let missing = Uuid::new_v4();
        state.custom_mixes = vec![
            custom_mix(a2, "A2", MixKind::Hardware),
            custom_mix(a3, "A3", MixKind::Hardware),
            custom_mix(a4, "A4", MixKind::Hardware),
            custom_mix(a5, "A5", MixKind::Hardware),
            custom_mix(b2, "B2", MixKind::Virtual),
            custom_mix(b3, "B3", MixKind::Virtual),
        ];

        let visible = vec![
            MixColumnId::Monitor,
            MixColumnId::Custom { id: a2 },
            MixColumnId::Stream,
            MixColumnId::Custom { id: a3 },
            MixColumnId::Custom { id: b2 },
            MixColumnId::Custom { id: a4 },
            MixColumnId::Custom { id: b3 },
            MixColumnId::Custom { id: a5 },
            MixColumnId::Custom { id: missing },
        ];

        let (hw, virt) = partition_potato_master_buses(&state, &visible);
        assert_eq!(
            hw,
            vec![
                MixColumnId::Monitor,
                MixColumnId::Custom { id: a2 },
                MixColumnId::Custom { id: a3 },
                MixColumnId::Custom { id: a4 },
                MixColumnId::Custom { id: a5 },
            ]
        );
        assert_eq!(
            virt,
            vec![
                MixColumnId::Stream,
                MixColumnId::Custom { id: b2 },
                MixColumnId::Custom { id: b3 },
                MixColumnId::Custom { id: missing },
            ]
        );
    }

    #[test]
    fn custom_mix_device_label_returns_select_device_when_unassigned() {
        let outputs = vec![AudioDeviceInfo {
            id: "out-1".into(),
            name: "Headphones (Focusrite)".into(),
            direction: AudioDirection::Output,
            is_default: false,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        }];

        assert_eq!(custom_mix_device_label(None, &outputs), "Select device");
        assert_eq!(custom_mix_device_label(Some(""), &outputs), "Select device");
        assert_eq!(
            custom_mix_device_label(Some("   "), &outputs),
            "Select device"
        );
        assert_eq!(
            custom_mix_device_label(Some("out-1"), &outputs),
            "Headphones (Focusrite)"
        );
        assert_eq!(
            custom_mix_device_label(Some("missing-id"), &outputs),
            "Disconnected device"
        );
    }

    #[test]
    fn mix_menu_target_maps_all_column_variants() {
        let id = Uuid::new_v4();
        assert_eq!(
            mix_menu_target(MixColumnId::Monitor),
            MatrixMixTarget::Monitor
        );
        assert_eq!(
            mix_menu_target(MixColumnId::Stream),
            MatrixMixTarget::Stream
        );
        assert_eq!(
            mix_menu_target(MixColumnId::Custom { id }),
            MatrixMixTarget::Custom(id)
        );
    }

    #[test]
    fn format_compact_db_formats_unity_negative_positive_and_silence() {
        assert_eq!(format_compact_db(-96.0), "-inf");
        assert_eq!(format_compact_db(f32::NAN), "-inf");
        assert_eq!(format_compact_db(0.0), "0.0");
        assert_eq!(format_compact_db(-6.0), "-6");
        assert_eq!(format_compact_db(-6.5), "-6.5");
        assert_eq!(format_compact_db(3.0), "+3");
        assert_eq!(format_compact_db(2.5), "+2.5");
    }
}
