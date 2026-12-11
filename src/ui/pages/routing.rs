//! Routing page: dynamic Custom Mixes manager (`+ Add Mix`, rename, delete, output device,
//! gain, mute), Channel × Mix Routing Matrix grid, and AudLink Virtual Audio Driver status.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, Hsla, IntoElement, MouseButton,
    Stateful,
};

use crate::audio::app_routing::{detect_virtual_sink_summary, VirtualSinkProvider};
use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, BananaBus, CustomMixState, MixKind, MAX_CUSTOM_MIXES,
};
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{
    button, icon_button, primary_button, segmented, slider, switch, text_input, SliderInput,
    TextFieldId, ViewAction,
};
use crate::ui::design::icons::{
    icon, CHECK, CHEVRON_DOWN, FOLDER, PENCIL, PLUS, REFRESH, ROUTING, SPEAKER, TRASH, VOLUME,
    VOLUME_MUTED,
};
use crate::ui::design::theme::{alpha, parse_hex_color, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE, TEXT_SECTION,
};
use crate::ui::model::{
    device_display_name, format_db, format_percent, gain_db_to_ratio, ratio_to_gain_db,
};
use crate::ui::overlays::popovers::PopoverKind;
use crate::ui::state::MixerView;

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
                            .size(px(38.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(RADIUS_CARD))
                            .bg(p.accent_subtle)
                            .child(icon(ROUTING, 20.0, p.accent)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_PAGE_TITLE))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Routing & Custom Mixes"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .text_color(p.text_secondary)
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
            .bg(p.bg_surface)
            .border_1()
            .border_color(if vm { alpha(p.warn, 0.45) } else { p.border_subtle })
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
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Voicemeeter Bus Matrix (A1–A3 / B1–B2)"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_secondary)
                            .child("Opt-in: enables A1–A3 / B1–B2 bus switches on channel strips, independent A2/A3/B2 outputs in the Master Dock, and full 5-bus matrix columns."),
                    ),
            )
            .child(switch(
                "rt-vm-mode-sw",
                vm,
                p.warn,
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
            let accent = if bus.is_hardware() {
                p.accent
            } else {
                p.success
            };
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
                    .bg(p.bg_inset)
                    .border_1()
                    .border_color(p.bg_subtle)
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().size(px(8.0)).rounded(px(RADIUS_PILL)).bg(accent))
                    .child(
                        div()
                            .w(px(140.0))
                            .flex_none()
                            .truncate()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .w(px(96.0))
                            .flex_none()
                            .h(px(18.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(RADIUS_PILL))
                            .bg(p.bg_elevated)
                            .text_size(px(10.5))
                            .text_color(p.text_muted)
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
                            .bg(p.bg_elevated)
                            .border_1()
                            .border_color(p.border_subtle)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.bg_hover))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_secondary)
                                    .child(dev_name),
                            )
                            .child(icon(CHEVRON_DOWN, 11.0, p.text_muted)),
                        PopoverKind::OutputDevice(bus),
                        cx,
                    ))
                    .child(div().flex_1().min_w(px(80.0)).child(slider(
                        ElementId::Name(format!("rt-bus-fdr-{bus:?}").into()),
                        false,
                        gain_db_to_ratio(st.gain_db),
                        if st.muted { p.text_muted } else { accent },
                        p,
                        cx,
                        move |view, input, cx| view.bus_slider_input(bus, input, cx),
                    )))
                    .child(
                        div()
                            .w(px(54.0))
                            .text_right()
                            .text_size(px(TEXT_CAPTION))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .text_color(if st.muted {
                                p.text_muted
                            } else {
                                p.text_secondary
                            })
                            .child(readout),
                    )
                    .child(
                        icon_button(
                            ElementId::Name(format!("rt-bus-mute-{bus:?}").into()),
                            if st.muted { VOLUME_MUTED } else { VOLUME },
                            if st.muted { p.danger } else { p.text_secondary },
                            p,
                        )
                        .size(px(26.0))
                        .when(st.muted, |d| d.bg(alpha(p.danger, 0.14)))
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
                    .bg(p.bg_inset)
                    .border_1()
                    .border_color(p.bg_subtle)
                    .text_size(px(TEXT_CONTROL))
                    .text_color(p.text_muted)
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
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_default)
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
                            .text_size(px(TEXT_SECTION))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Output Mixes"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .text_color(p.text_muted)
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
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_muted)
                    .child("Custom Mixes"),
            )
            .child(custom_col)
            .child(
                div()
                    .pt(px(4.0))
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_muted)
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
        let accent = parse_hex_color(&mix.color_accent, p.accent);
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
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(mix.name.clone()),
                )
                .child(
                    icon_button(
                        ElementId::Name(format!("rt-mix-edit-{mix_id}").into()),
                        PENCIL,
                        p.text_muted,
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
            .bg(p.bg_inset)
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
                    .bg(p.bg_elevated)
                    .border_1()
                    .border_color(p.border_subtle)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_secondary)
                            .child(dev_name),
                    )
                    .child(icon(CHEVRON_DOWN, 11.0, p.text_muted)),
                PopoverKind::CustomMixOutputDevice(mix_id),
                cx,
            ))
            .child(div().flex_1().min_w(px(80.0)).child(slider(
                ElementId::Name(format!("rt-mix-fdr-{mix_id}").into()),
                false,
                gain_db_to_ratio(mix.gain_db),
                if mix.muted { p.text_muted } else { accent },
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
                    .text_size(px(TEXT_CAPTION))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(if mix.muted {
                        p.text_muted
                    } else {
                        p.text_secondary
                    })
                    .child(readout),
            )
            .child(
                icon_button(
                    ElementId::Name(format!("rt-mix-mute-{mix_id}").into()),
                    if cur_muted { VOLUME_MUTED } else { VOLUME },
                    if cur_muted {
                        p.danger
                    } else {
                        p.text_secondary
                    },
                    p,
                )
                .size(px(26.0))
                .when(cur_muted, |d| d.bg(alpha(p.danger, 0.14)))
                .on_click(
                    cx.listener(move |view, _, _, cx| view.toggle_custom_mix_mute(mix_id, cx)),
                ),
            )
            .child(
                icon_button(
                    ElementId::Name(format!("rt-mix-del-{mix_id}").into()),
                    TRASH,
                    p.text_muted,
                    p,
                )
                .size(px(26.0))
                .hover(|s| s.bg(alpha(p.danger, 0.14)))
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
            .border_color(p.border_subtle)
            .child(
                div()
                    .w(px(172.0))
                    .flex_none()
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_muted)
                    .child("Channel"),
            );

        for &(bus, label, col_w) in &visible_buses {
            let accent = if bus.is_hardware() {
                p.accent
            } else {
                p.success
            };
            head = head.child(
                div()
                    .w(px(col_w))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(accent)
                    .child(label),
            );
        }
        for mix in &self.state.custom_mixes {
            let accent = parse_hex_color(&mix.color_accent, p.accent);
            head = head.child(
                div()
                    .w(px(76.0))
                    .flex_none()
                    .px(px(4.0))
                    .truncate()
                    .text_center()
                    .text_size(px(TEXT_CAPTION))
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
                .border_color(p.bg_subtle)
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
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::MEDIUM)
                                .child(ch.name.clone()),
                        ),
                );

            for &(bus, _, col_w) in &visible_buses {
                let on = ch.bus_routes.get(bus);
                let accent = if bus.is_hardware() {
                    p.accent
                } else {
                    p.success
                };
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
                let accent = parse_hex_color(&mix.color_accent, p.accent);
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
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_default)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(TEXT_SECTION))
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
        let summary = detect_virtual_sink_summary(&self.devices);
        let providers = summary.provider_counts();
        let has_sinks = !providers.is_empty();
        let accent = if has_sinks { p.success } else { p.warn };

        let mut provider_pills = div().flex().flex_wrap().gap(px(6.0));
        if providers.is_empty() {
            provider_pills = provider_pills.child(sink_provider_pill(
                "Zero-Driver Loopback Mode".to_owned(),
                p.warn,
            ));
        } else {
            for (provider, count) in providers {
                let unit = if count == 1 { "sink" } else { "sinks" };
                let label = format!("{} · {count} {unit}", provider.label());
                let color = match provider {
                    VirtualSinkProvider::AudLinkVad => p.success,
                    VirtualSinkProvider::ElgatoWaveLink | VirtualSinkProvider::VbCable => p.accent,
                    _ => p.success,
                };
                provider_pills = provider_pills.child(sink_provider_pill(label, color));
            }
        }

        let companion = if let Some((sink, _provider)) = summary.recommended_discord_output.clone()
        {
            let capture_hint = summary
                .discord_capture_hint()
                .unwrap_or_else(|| sink.name.clone());
            let already_routed =
                self.state.master.stream.output_device_id.as_deref() == Some(sink.id.as_str());
            let sink_id = sink.id.clone();
            let sink_name = sink.name.clone();
            let hint_for_click = Some(capture_hint.clone());

            let action: gpui::AnyElement = if already_routed {
                div()
                    .px(px(10.0))
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(alpha(p.success, 0.14))
                    .border_1()
                    .border_color(alpha(p.success, 0.45))
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.success)
                    .child(icon(CHECK, 13.0, p.success))
                    .child(format!("Stream Mix → {}", sink.name))
                    .into_any_element()
            } else {
                primary_button(
                    "rt-route-stream-virtual",
                    format!("Route Stream Mix → {}", sink.name),
                    p,
                )
                .h(px(28.0))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.route_stream_to_virtual_sink(
                        sink_id.clone(),
                        sink_name.clone(),
                        hint_for_click.clone(),
                        cx,
                    );
                }))
                .into_any_element()
            };

            div()
                .p(px(12.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_inset)
                .border_1()
                .border_color(if already_routed {
                    alpha(p.success, 0.45)
                } else {
                    p.bg_subtle
                })
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child("Discord & OBS Processed-Mic Routing"),
                        )
                        .child(action),
                )
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_secondary)
                        .child(format!(
                            "Then select \"{capture_hint}\" as your Input Device in Discord or OBS to send your RNNoise + EQ + VST3 voice live."
                        )),
                )
        } else {
            div()
                .p(px(12.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_inset)
                .border_1()
                .border_color(alpha(p.warn, 0.35))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_secondary)
                        .child("AudLink works right now in Zero-Driver mode (100% anti-cheat safe via Windows Process Loopback). Install free WHQL-signed VB-Cable to unlock full per-app isolation and 1-click Discord/OBS MicFX in 30 seconds for $0."),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            primary_button("rt-get-vbcable", "Get Free VB-Cable (WHQL)", p)
                                .h(px(28.0))
                                .on_click(cx.listener(|view, _, _, cx| view.open_vb_cable_page(cx))),
                        )
                        .child(
                            button("rt-vad-refresh", Some(REFRESH), "Refresh Devices", p)
                                .on_click(cx.listener(|view, _, _, cx| view.refresh_devices(cx))),
                        ),
                )
        };

        div()
            .p(px(16.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_default)
            .flex()
            .flex_col()
            .gap(px(12.0))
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
                                    .bg(alpha(accent, 0.16))
                                    .child(icon(SPEAKER, 15.0, accent)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_CONTROL))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Virtual Audio Sinks & Discord/OBS Routing"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(TEXT_CAPTION))
                                            .text_color(p.text_secondary)
                                            .child(if has_sinks {
                                                "Auto-detected WHQL virtual sinks for per-app AudioPolicyConfig isolation and Discord/OBS MicFX."
                                            } else {
                                                "Zero-Driver WASAPI Process Loopback active — add optional WHQL virtual cables anytime."
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        button("vad-open-dir", Some(FOLDER), "Driver Folder", p)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.open_driver_folder(cx);
                            })),
                    ),
            )
            .child(provider_pills)
            .child(companion)
    }
}

fn sink_provider_pill(label: String, color: Hsla) -> Div {
    div()
        .px(px(10.0))
        .h(px(24.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .rounded(px(RADIUS_PILL))
        .bg(alpha(color, 0.14))
        .border_1()
        .border_color(alpha(color, 0.35))
        .text_size(px(TEXT_CAPTION))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(div().size(px(6.0)).rounded(px(RADIUS_PILL)).bg(color))
        .child(label)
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
                d.bg(p.bg_inset)
                    .border_1()
                    .border_color(p.border_subtle)
                    .hover(|s| s.bg(p.bg_hover))
            }
        })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_sink_summary_groups_multi_provider_endpoints() {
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
            dev("CABLE Input (VB-Audio Virtual Cable)", false),
            dev("Speakers (Realtek)", false),
        ];
        let summary = detect_virtual_sink_summary(&list);
        assert_eq!(
            summary.provider_counts(),
            vec![
                (VirtualSinkProvider::AudLinkVad, 1),
                (VirtualSinkProvider::ElgatoWaveLink, 1),
                (VirtualSinkProvider::VbCable, 1),
            ]
        );
    }
}
