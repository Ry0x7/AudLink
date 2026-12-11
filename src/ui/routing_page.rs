//! Routing page: dynamic Custom Mixes manager (`+ Add Mix`, rename, delete, output device,
//! gain, mute), Channel × Mix Routing Matrix grid, and AudLink Virtual Audio Driver status.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, Hsla, IntoElement, MouseButton,
    Stateful,
};

use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, BananaBus, CustomMixState, MixKind, MAX_CUSTOM_MIXES,
};
use crate::ui::app_logo::channel_avatar;
use crate::ui::controls::{
    button, icon_button, primary_button, segmented, slider, switch, text_input, SliderInput,
    TextFieldId, ViewAction,
};
use crate::ui::icons::{
    icon, CHECK, CHEVRON_DOWN, FOLDER, PENCIL, PLUS, REFRESH, ROUTING, SPEAKER, TRASH, VOLUME,
    VOLUME_MUTED,
};
use crate::ui::mixer_view::MixerView;
use crate::ui::overlays::PopoverKind;
use crate::ui::theme::{
    alpha, device_display_name, format_db, format_percent, gain_db_to_ratio, parse_hex_color,
    ratio_to_gain_db, tabular_nums, Palette, RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL,
};

const VAD_ENDPOINTS: [&str; 9] = [
    "AudLink System",
    "AudLink Game",
    "AudLink Music",
    "AudLink Voice Chat",
    "AudLink Browser",
    "AudLink SFX",
    "AudLink Mic FX",
    "AudLink Stream Mix",
    "AudLink Aux Mix",
];

/// Counts installed AudLink virtual driver endpoints and Wave Link virtual endpoints.
pub(crate) fn detect_virtual_driver_endpoints(devices: &[AudioDeviceInfo]) -> (usize, usize) {
    let audlink = devices
        .iter()
        .filter(|d| d.name.to_ascii_lowercase().contains("audlink"))
        .count();
    let elgato = devices.iter().filter(|d| d.is_elgato_virtual).count();
    (audlink, elgato)
}

impl MixerView {
    pub(crate) fn render_routing_page(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let pro = self.is_pro();
        let outputs = self.devices_in(AudioDirection::Output);

        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .size(px(34.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(9.0))
                            .bg(alpha(p.blue, 0.14))
                            .child(icon(ROUTING, 18.0, p.blue)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(17.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Routing & Custom Mixes"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(p.ink2)
                                    .child("Route any channel to built-in buses or dynamic custom output mixes"),
                            ),
                    ),
            )
            .child(
                button("rt-refresh-dev", Some(REFRESH), "Refresh Devices", &p)
                    .on_click(cx.listener(|view, _, _, cx| view.refresh_devices(cx))),
            );

        let vm = self.is_voicemeeter();
        let vm_toggle_card = div()
            .p(px(14.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.card)
            .border_1()
            .border_color(if vm { alpha(p.amber, 0.45) } else { p.hairline })
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Voicemeeter Bus Matrix (A1–A3 / B1–B2)"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(p.ink2)
                            .child("Opt-in: enables A1–A3 / B1–B2 bus switches on channel strips, independent A2/A3/B2 outputs in the Master Dock, and full 5-bus matrix columns."),
                    ),
            )
            .child(switch(
                "rt-vm-mode-sw",
                vm,
                p.amber,
                &p,
                cx,
                |view, cx| view.set_voicemeeter_mode(!view.settings.voicemeeter_mode, cx),
            ));

        div()
            .id("routing-page")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_y_scroll()
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(header)
            .child(vm_toggle_card)
            .child(self.render_mixes_section(&outputs, pro, &p, cx))
            .child(self.render_routing_matrix(&p, cx))
            .child(self.render_vad_status_card(&p, cx))
    }

    fn render_mixes_section(
        &self,
        outputs: &[AudioDeviceInfo],
        pro: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let kind_hw: ViewAction = Rc::new(|v, cx| {
            v.new_mix_kind = MixKind::Hardware;
            cx.notify();
        });
        let kind_virt: ViewAction = Rc::new(|v, cx| {
            v.new_mix_kind = MixKind::Virtual;
            cx.notify();
        });

        let add_bar = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_1().min_w(px(180.0)).child(text_input(
                "rt-new-mix-name",
                TextFieldId::NewMixName,
                &self.new_mix_name_draft,
                "New custom mix name (e.g. Headphone Cue, OBS VOD)",
                Some(PLUS),
                self.focused_field == Some(TextFieldId::NewMixName),
                p,
                cx,
            )))
            .child(segmented(
                "rt-new-mix-kind",
                vec![
                    (
                        "Hardware".into(),
                        self.new_mix_kind == MixKind::Hardware,
                        kind_hw,
                    ),
                    (
                        "Virtual".into(),
                        self.new_mix_kind == MixKind::Virtual,
                        kind_virt,
                    ),
                ],
                p,
                cx,
            ))
            .child(
                primary_button("rt-add-mix-btn", "+ Add Mix", p)
                    .h(px(28.0))
                    .when(self.state.custom_mixes.len() >= MAX_CUSTOM_MIXES, |d| {
                        d.opacity(0.45)
                    })
                    .on_click(cx.listener(|view, _, _, cx| view.create_mix_from_draft(cx))),
            );

        // Built-in mixes: plain English by default; 5 Voicemeeter buses ONLY when opted in
        let vm = self.is_voicemeeter();
        let builtin_list: Vec<(BananaBus, &str, &str)> = if vm {
            vec![
                (BananaBus::A1, "My Mix (A1)", "Hardware"),
                (BananaBus::B1, "Stream Mix (B1)", "Virtual"),
                (BananaBus::A2, "Speakers (A2)", "Hardware"),
                (BananaBus::A3, "Aux Out (A3)", "Hardware"),
                (BananaBus::B2, "Voice / Rec (B2)", "Virtual"),
            ]
        } else {
            vec![
                (BananaBus::A1, "My Mix", "Headset / IEM"),
                (BananaBus::B1, "Stream Mix", "Broadcast"),
            ]
        };
        let mut builtin_rows = div().flex().flex_col().gap(px(6.0));
        for (bus, title, kind_lbl) in builtin_list {
            let st = self.state.master.bus(bus);
            let accent = if bus.is_hardware() { p.blue } else { p.mint };
            let dev_name =
                device_display_name(st.output_device_id.as_deref(), outputs, "System default");
            let readout = if pro {
                format_db(st.gain_db)
            } else {
                format_percent(st.gain_db)
            };
            builtin_rows = builtin_rows.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(p.inset)
                    .border_1()
                    .border_color(p.subtle)
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().size(px(8.0)).rounded(px(RADIUS_PILL)).bg(accent))
                    .child(
                        div()
                            .w(px(140.0))
                            .flex_none()
                            .truncate()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .h(px(18.0))
                            .flex()
                            .items_center()
                            .rounded(px(RADIUS_PILL))
                            .bg(p.elevated)
                            .text_size(px(10.5))
                            .text_color(p.ink3)
                            .child(kind_lbl),
                    )
                    .child(Self::popover_opener(
                        div()
                            .id(ElementId::Name(format!("rt-bus-dev-{bus:?}").into()))
                            .w(px(210.0))
                            .h(px(26.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .rounded(px(RADIUS_CONTROL - 1.0))
                            .bg(p.elevated)
                            .border_1()
                            .border_color(p.hairline)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.hover))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(11.5))
                                    .text_color(p.ink2)
                                    .child(dev_name),
                            )
                            .child(icon(CHEVRON_DOWN, 11.0, p.ink3)),
                        PopoverKind::OutputDevice(bus),
                        cx,
                    ))
                    .child(div().flex_1().min_w(px(80.0)).child(slider(
                        ElementId::Name(format!("rt-bus-fdr-{bus:?}").into()),
                        false,
                        gain_db_to_ratio(st.gain_db),
                        if st.muted { p.ink3 } else { accent },
                        p,
                        cx,
                        move |view, input, cx| view.bus_slider_input(bus, input, cx),
                    )))
                    .child(
                        div()
                            .w(px(54.0))
                            .text_right()
                            .text_size(px(11.5))
                            .font_features(tabular_nums())
                            .text_color(if st.muted { p.ink3 } else { p.ink2 })
                            .child(readout),
                    )
                    .child(
                        icon_button(
                            ElementId::Name(format!("rt-bus-mute-{bus:?}").into()),
                            if st.muted { VOLUME_MUTED } else { VOLUME },
                            if st.muted { p.red } else { p.ink2 },
                            p,
                        )
                        .size(px(26.0))
                        .when(st.muted, |d| d.bg(alpha(p.red, 0.14)))
                        .on_click(cx.listener(move |view, _, _, cx| view.toggle_bus_mute(bus, cx))),
                    ),
            );
        }

        // Dynamic custom mixes
        let mut custom_col = div().flex().flex_col().gap(px(6.0));
        if self.state.custom_mixes.is_empty() {
            custom_col = custom_col.child(
                div()
                    .px(px(12.0))
                    .py(px(14.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(p.inset)
                    .border_1()
                    .border_color(p.subtle)
                    .text_size(px(12.0))
                    .text_color(p.ink3)
                    .child("No custom mixes yet — add one above (e.g. VOD Track, Discord Feed, Studio Monitors)."),
            );
        } else {
            for mix in &self.state.custom_mixes {
                custom_col = custom_col.child(self.render_custom_mix_row(mix, outputs, pro, p, cx));
            }
        }

        div()
            .p(px(16.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Output Mixes"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_features(tabular_nums())
                            .text_color(p.ink3)
                            .child(format!(
                                "{} / {} custom mixes",
                                self.state.custom_mixes.len(),
                                MAX_CUSTOM_MIXES
                            )),
                    ),
            )
            .child(add_bar)
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ink3)
                    .child("Custom Mixes"),
            )
            .child(custom_col)
            .child(
                div()
                    .pt(px(4.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ink3)
                    .child("Built-in Studio Buses"),
            )
            .child(builtin_rows)
    }

    fn render_custom_mix_row(
        &self,
        mix: &CustomMixState,
        outputs: &[AudioDeviceInfo],
        pro: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mix_id = mix.id;
        let accent = parse_hex_color(&mix.color_accent, p.blue);
        let dev_name =
            device_display_name(mix.output_device_id.as_deref(), outputs, "System default");
        let readout = if pro {
            format_db(mix.gain_db)
        } else {
            format_percent(mix.gain_db)
        };
        let renaming = self.focused_field == Some(TextFieldId::MixRename(mix_id));
        let cur_gain = mix.gain_db;
        let cur_muted = mix.muted;
        let cur_name = mix.name.clone();

        let name_slot: gpui::AnyElement = if renaming {
            div()
                .w(px(150.0))
                .child(text_input(
                    ElementId::Name(format!("rt-mix-ren-{mix_id}").into()),
                    TextFieldId::MixRename(mix_id),
                    &self.rename_draft,
                    "Mix name",
                    None,
                    true,
                    p,
                    cx,
                ))
                .into_any_element()
        } else {
            div()
                .w(px(150.0))
                .flex_none()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(mix.name.clone()),
                )
                .child(
                    icon_button(
                        ElementId::Name(format!("rt-mix-edit-{mix_id}").into()),
                        PENCIL,
                        p.ink3,
                        p,
                    )
                    .size(px(22.0))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.start_mix_rename(mix_id, &cur_name, cx);
                    })),
                )
                .into_any_element()
        };

        div()
            .id(ElementId::Name(format!("rt-mix-{mix_id}").into()))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.inset)
            .border_1()
            .border_color(alpha(accent, 0.35))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().size(px(8.0)).rounded(px(RADIUS_PILL)).bg(accent))
            .child(name_slot)
            .child(
                div()
                    .px(px(7.0))
                    .h(px(18.0))
                    .flex()
                    .items_center()
                    .rounded(px(RADIUS_PILL))
                    .bg(alpha(accent, 0.14))
                    .text_size(px(10.5))
                    .text_color(accent)
                    .child(match mix.kind {
                        MixKind::Hardware => "Hardware",
                        MixKind::Virtual => "Virtual",
                    }),
            )
            .child(Self::popover_opener(
                div()
                    .id(ElementId::Name(format!("rt-mix-dev-{mix_id}").into()))
                    .w(px(200.0))
                    .h(px(26.0))
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(RADIUS_CONTROL - 1.0))
                    .bg(p.elevated)
                    .border_1()
                    .border_color(p.hairline)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.hover))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(p.ink2)
                            .child(dev_name),
                    )
                    .child(icon(CHEVRON_DOWN, 11.0, p.ink3)),
                PopoverKind::CustomMixOutputDevice(mix_id),
                cx,
            ))
            .child(div().flex_1().min_w(px(80.0)).child(slider(
                ElementId::Name(format!("rt-mix-fdr-{mix_id}").into()),
                false,
                gain_db_to_ratio(mix.gain_db),
                if mix.muted { p.ink3 } else { accent },
                p,
                cx,
                move |view, input, cx| {
                    let next = match input {
                        SliderInput::Set(r) => ratio_to_gain_db(r),
                        SliderInput::Step(d) => ((cur_gain.max(-60.0) + d) * 10.0).round() / 10.0,
                        SliderInput::Reset => 0.0,
                    };
                    view.set_custom_mix_gain(mix_id, next, cx);
                },
            )))
            .child(
                div()
                    .w(px(54.0))
                    .text_right()
                    .text_size(px(11.5))
                    .font_features(tabular_nums())
                    .text_color(if mix.muted { p.ink3 } else { p.ink2 })
                    .child(readout),
            )
            .child(
                icon_button(
                    ElementId::Name(format!("rt-mix-mute-{mix_id}").into()),
                    if cur_muted { VOLUME_MUTED } else { VOLUME },
                    if cur_muted { p.red } else { p.ink2 },
                    p,
                )
                .size(px(26.0))
                .when(cur_muted, |d| d.bg(alpha(p.red, 0.14)))
                .on_click(
                    cx.listener(move |view, _, _, cx| view.toggle_custom_mix_mute(mix_id, cx)),
                ),
            )
            .child(
                icon_button(
                    ElementId::Name(format!("rt-mix-del-{mix_id}").into()),
                    TRASH,
                    p.ink3,
                    p,
                )
                .size(px(26.0))
                .hover(|s| s.bg(alpha(p.red, 0.14)))
                .on_click(cx.listener(move |view, _, _, cx| view.delete_custom_mix(mix_id, cx))),
            )
    }

    fn render_routing_matrix(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let vm = self.is_voicemeeter();
        let visible_buses: Vec<(BananaBus, &'static str, f32)> = if vm {
            vec![
                (BananaBus::A1, "A1", 52.0),
                (BananaBus::A2, "A2", 52.0),
                (BananaBus::A3, "A3", 52.0),
                (BananaBus::B1, "B1", 52.0),
                (BananaBus::B2, "B2", 52.0),
            ]
        } else {
            vec![
                (BananaBus::A1, "My Mix", 72.0),
                (BananaBus::B1, "Stream", 72.0),
            ]
        };

        let mut head = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .pb(px(6.0))
            .border_b_1()
            .border_color(p.hairline)
            .child(
                div()
                    .w(px(172.0))
                    .flex_none()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ink3)
                    .child("Channel"),
            );

        for &(bus, label, col_w) in &visible_buses {
            let accent = if bus.is_hardware() { p.blue } else { p.mint };
            head = head.child(
                div()
                    .w(px(col_w))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent)
                    .child(label),
            );
        }
        for mix in &self.state.custom_mixes {
            let accent = parse_hex_color(&mix.color_accent, p.blue);
            head = head.child(
                div()
                    .w(px(76.0))
                    .flex_none()
                    .px(px(4.0))
                    .truncate()
                    .text_center()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent)
                    .child(mix.name.clone()),
            );
        }

        let mut rows = div().flex().flex_col().gap(px(5.0)).child(head);
        for ch in &self.state.channels {
            let ch_id = ch.id;
            let mut row = div()
                .py(px(4.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .border_b_1()
                .border_color(p.subtle)
                .child(
                    div()
                        .w(px(172.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(channel_avatar(ch, 22.0, p))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .child(ch.name.clone()),
                        ),
                );

            for &(bus, _, col_w) in &visible_buses {
                let on = ch.bus_routes.get(bus);
                let accent = if bus.is_hardware() { p.blue } else { p.mint };
                row = row.child(
                    div()
                        .w(px(col_w))
                        .flex_none()
                        .flex()
                        .justify_center()
                        .child(
                            matrix_cell(
                                ElementId::Name(format!("mtx-{}-{bus:?}", ch_id.0).into()),
                                on,
                                accent,
                                p,
                            )
                            .on_click(cx.listener(
                                move |view, _, _, cx| {
                                    view.toggle_channel_bus(ch_id, bus, cx);
                                },
                            )),
                        ),
                );
            }

            for mix in &self.state.custom_mixes {
                let mix_id = mix.id;
                let routed = ch
                    .custom_sends
                    .iter()
                    .find(|s| s.mix_id == mix_id)
                    .is_some_and(|s| s.routed);
                let accent = parse_hex_color(&mix.color_accent, p.blue);
                row = row.child(
                    div().w(px(76.0)).flex_none().flex().justify_center().child(
                        matrix_cell(
                            ElementId::Name(format!("mtx-{}-{mix_id}", ch_id.0).into()),
                            routed,
                            accent,
                            p,
                        )
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_channel_custom_mix(ch_id, mix_id, !routed, cx);
                        })),
                    ),
                );
            }
            rows = rows.child(row);
        }

        div()
            .p(px(16.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Channel × Mix Routing Matrix"),
            )
            .child(
                div()
                    .id("routing-matrix-scroll")
                    .w_full()
                    .overflow_x_scroll()
                    .child(rows),
            )
    }

    fn render_vad_status_card(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let (audlink_cnt, elgato_cnt) = detect_virtual_driver_endpoints(&self.devices);
        let installed = audlink_cnt > 0;
        let (badge_txt, badge_color) = if installed {
            (format!("Installed · {audlink_cnt} endpoints"), p.mint)
        } else if elgato_cnt > 0 {
            (
                format!("Using Process Loopback + {elgato_cnt} Wave Link endpoints"),
                p.blue,
            )
        } else {
            (
                "Optional Driver Not Installed (Process Loopback Active)".to_owned(),
                p.amber,
            )
        };

        let mut chips = div().flex().flex_wrap().gap(px(6.0));
        for ep in VAD_ENDPOINTS {
            let live = self.devices.iter().any(|d| {
                d.name
                    .to_ascii_lowercase()
                    .contains(&ep.to_ascii_lowercase())
            });
            chips = chips.child(
                div()
                    .px(px(8.0))
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .rounded(px(RADIUS_PILL))
                    .bg(p.inset)
                    .border_1()
                    .border_color(if live { alpha(p.mint, 0.4) } else { p.subtle })
                    .child(div().size(px(5.0)).rounded(px(RADIUS_PILL)).bg(if live {
                        p.mint
                    } else {
                        p.ink3
                    }))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(if live { p.ink } else { p.ink3 })
                            .child(ep),
                    ),
            );
        }

        div()
            .p(px(16.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.card)
            .border_1()
            .border_color(p.hairline)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .size(px(30.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(RADIUS_CONTROL))
                                    .bg(alpha(badge_color, 0.16))
                                    .child(icon(SPEAKER, 15.0, badge_color)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("AudLink Virtual Audio Driver"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(p.ink2)
                                            .child("Per-app WASAPI capture works out of the box; install the optional WaveRT driver for virtual Windows devices."),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .px(px(10.0))
                                    .h(px(24.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .rounded(px(RADIUS_PILL))
                                    .bg(alpha(badge_color, 0.14))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(badge_color)
                                    .child(
                                        div()
                                            .size(px(6.0))
                                            .rounded(px(RADIUS_PILL))
                                            .bg(badge_color),
                                    )
                                    .child(badge_txt),
                            )
                            .child(
                                button("vad-open-dir", Some(FOLDER), "Driver Folder", p)
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.open_driver_folder(cx);
                                    })),
                            ),
                    ),
            )
            .child(chips)
    }
}

fn matrix_cell(id: ElementId, active: bool, accent: Hsla, p: &Palette) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .size(px(26.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .cursor_pointer()
        .map(|d| {
            if active {
                d.bg(accent)
                    .child(icon(CHECK, 13.0, p.white))
                    .hover(|s| s.opacity(0.9))
            } else {
                d.bg(p.inset)
                    .border_1()
                    .border_color(p.hairline)
                    .hover(|s| s.bg(p.hover))
            }
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_driver_detector_counts_audlink_and_elgato_endpoints() {
        let dev = |name: &str, elgato: bool| AudioDeviceInfo {
            id: name.to_owned(),
            name: name.to_owned(),
            direction: AudioDirection::Output,
            is_default: false,
            is_elgato_virtual: elgato,
            sample_rate: 48_000,
            channels: 2,
        };
        let list = vec![
            dev("AudLink System", false),
            dev("AudLink Stream Mix", false),
            dev("Wave Link Game", true),
            dev("Speakers (Realtek)", false),
        ];
        assert_eq!(detect_virtual_driver_endpoints(&list), (2, 1));
    }
}
