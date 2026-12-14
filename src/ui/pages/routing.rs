//! Routing page: dynamic Custom Mixes manager (`+ Add Mix`, rename, delete, output device,
//! gain, mute), Channel × Mix Routing Matrix grid, and AudLink Virtual Audio Driver status.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, Hsla, IntoElement, MouseButton,
    Stateful,
};

use crate::audio::app_routing::{
    detect_virtual_sink_summary, is_virtual_endpoint, VirtualSinkProvider,
};
use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, BananaBus, CustomMixState, MixColumnId, MixKind,
    MAX_CUSTOM_MIXES,
};
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{
    button, danger_icon_button, drag_badge_view, icon_button, primary_button, segmented, slider,
    text_input, DragMixColumn, SliderInput, TextFieldId, ViewAction,
};
use crate::ui::design::icons::{
    icon, ALERT_TRIANGLE, CHECK, CHEVRON_DOWN, FOLDER, GRIP_VERTICAL, PENCIL, PLUS, REFRESH,
    ROUTING, SHIELD_CHECK, SLIDERS, SPARKLES, SPEAKER, TRASH, VOLUME, VOLUME_MUTED,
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
use crate::ui::pages::{page_column, page_scaffold};
use crate::ui::state::{MixKindFilter, MixerView};

pub(crate) fn builtin_mix_is_virtual(bus: BananaBus, device_is_virtual: bool) -> bool {
    !bus.is_hardware() || device_is_virtual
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
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        button(
                            "rt-auto-sep",
                            Some(SPARKLES),
                            if self.separating_apps {
                                "Separating…"
                            } else {
                                "Auto-Separate Apps"
                            },
                            &p,
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.auto_separate_running_apps(cx);
                        })),
                    )
                    .child(
                        button("rt-refresh-dev", Some(REFRESH), "Refresh Devices", &p)
                            .on_click(cx.listener(|view, _, _, cx| view.refresh_devices(cx))),
                    ),
            );

        let top_detected_vm = self.detected_voicemeeter_xmls.first().cloned();
        let vm_import_actions = div()
            .flex_none()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(
                button(
                    "rt-load-potato",
                    Some(SLIDERS),
                    "Load Potato (A1-A5 / B1-B3)",
                    &p,
                )
                .on_click(cx.listener(|view, _, _, cx| {
                    view.apply_voicemeeter_potato_preset(cx);
                })),
            )
            .when_some(top_detected_vm, |d, path| {
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Voicemeeter.xml")
                    .to_owned();
                d.child(
                    button(
                        "rt-vm-import-auto",
                        Some(SPARKLES),
                        format!("Import {name}"),
                        &p,
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.import_voicemeeter_file(path.clone(), cx);
                    })),
                )
            })
            .child(
                button(
                    "rt-vm-import-browse",
                    Some(FOLDER),
                    "Import Voicemeeter (.xml)…",
                    &p,
                )
                .on_click(cx.listener(|view, _, _, cx| view.pick_and_import_voicemeeter_xml(cx))),
            )
            .child(
                button("rt-vst-chain-import", Some(FOLDER), "Import VST Chain…", &p).on_click(
                    cx.listener(|view, _, _, cx| {
                        if let Some(id) = view.mic_or_first_channel_id() {
                            view.pick_and_import_vst_chain(id, cx);
                        }
                    }),
                ),
            );

        let import_card = div()
            .p(px(18.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_subtle)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Migration & Voicemeeter Import"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_secondary)
                            .child("Import Voicemeeter Banana / Potato (.xml) strips, DSP, and extra buses (A2/A3/B2/A4/A5/B3) as Custom Mixes. Backs up your current mix first."),
                    ),
            )
            .child(vm_import_actions);

        let diag_banner = self.render_routing_diagnostics_banner(&p, cx);

        page_scaffold(
            "routing-page",
            page_column()
                .child(header)
                .children(diag_banner)
                .child(import_card)
                .child(self.render_mixes_section(&outputs, pro, &p, cx))
                .child(self.render_routing_matrix(&p, cx))
                .child(self.render_vad_status_card(&p, cx)),
        )
    }

    fn render_routing_diagnostics_banner(
        &self,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let diag = self.routing_diagnostics();
        let single_iface_with_apps =
            diag.single_interface_mode && !diag.unisolated_app_channels.is_empty();
        let dup_count = diag.duplicate_loopback_channels.len();
        let out_count = diag.output_loopback_conflicts.len();
        let has_conflicts = dup_count > 0 || out_count > 0;
        if !single_iface_with_apps && !diag.system_overlap_warning && !has_conflicts {
            return None;
        }

        let tone = if has_conflicts || diag.system_overlap_warning {
            p.warn
        } else {
            p.accent
        };
        let (title, detail): (&'static str, String) = if has_conflicts {
            (
                "Routing Overlap Detected",
                format!(
                    "{dup_count} duplicate loopback channel(s) and {out_count} output feedback conflict(s) found."
                ),
            )
        } else if diag.system_overlap_warning {
            (
                "System Audio Overlaps App Channels",
                "Un-isolated System Audio shares an active output bus with per-app channels, which can double audio.".to_owned(),
            )
        } else {
            (
                "Single-Interface Echo-Safe Mode",
                format!(
                    "{} app channel(s) run via Process Loopback off A1 (0 virtual sinks detected).",
                    diag.unisolated_app_channels.len()
                ),
            )
        };

        let mut actions = div().flex().flex_wrap().items_center().gap(px(8.0));
        if !diag.system_isolated {
            if let (Some(sink_id), Some(sink_name)) = (
                diag.recommended_system_sink_id,
                diag.recommended_system_sink_name,
            ) {
                let label = format!("Isolate System -> {sink_name}");
                actions = actions.child(
                    primary_button("rt-diag-isolate", label, p)
                        .h(px(28.0))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.isolate_system_audio(sink_id.clone(), sink_name.clone(), cx);
                        })),
                );
            }
        }
        if has_conflicts || diag.system_overlap_warning {
            actions = actions.child(
                button("rt-diag-fix", Some(SHIELD_CHECK), "Fix Overlap", p)
                    .on_click(cx.listener(|view, _, _, cx| view.fix_routing_overlap(cx))),
            );
        }
        actions = actions.child(
            button(
                "rt-diag-autosep",
                Some(SPARKLES),
                if self.separating_apps {
                    "Separating…"
                } else {
                    "Auto-Separate Apps"
                },
                p,
            )
            .on_click(cx.listener(|view, _, _, cx| view.auto_separate_running_apps(cx))),
        );

        Some(
            div()
                .p(px(16.0))
                .rounded(px(RADIUS_CARD))
                .bg(p.bg_surface)
                .border_1()
                .border_color(alpha(tone, 0.42))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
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
                                .bg(alpha(tone, 0.14))
                                .child(icon(ALERT_TRIANGLE, 15.0, tone)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(TEXT_CONTROL))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(p.text_primary)
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_size(px(TEXT_CAPTION))
                                        .text_color(p.text_secondary)
                                        .child(detail),
                                ),
                        ),
                )
                .child(actions),
        )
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

        let filter = self.mix_list_filter;
        let filter_all: ViewAction = Rc::new(|v, cx| {
            v.mix_list_filter = MixKindFilter::All;
            cx.notify();
        });
        let filter_hw: ViewAction = Rc::new(|v, cx| {
            v.mix_list_filter = MixKindFilter::Hardware;
            cx.notify();
        });
        let filter_virt: ViewAction = Rc::new(|v, cx| {
            v.mix_list_filter = MixKindFilter::Virtual;
            cx.notify();
        });
        let device_is_virtual = |dev_id: Option<&str>| -> bool {
            let resolved = dev_id
                .filter(|s| !s.is_empty())
                .or_else(|| outputs.iter().find(|d| d.is_default).map(|d| d.id.as_str()));
            resolved.is_some_and(|id| {
                outputs
                    .iter()
                    .find(|d| d.id == id)
                    .is_some_and(is_virtual_endpoint)
            })
        };
        let matches_filter = |is_virt: bool| -> bool {
            match filter {
                MixKindFilter::All => true,
                MixKindFilter::Hardware => !is_virt,
                MixKindFilter::Virtual => is_virt,
            }
        };

        let ordered_cols = self.state.ordered_visible_mix_columns();
        let show_reorder = filter == MixKindFilter::All;

        let render_builtin_row = |bus: BananaBus,
                                  title: String,
                                  is_virt: bool,
                                  drag_col: Option<MixColumnId>,
                                  cx: &mut Context<Self>| {
            let st = self.state.master.bus(bus);
            let accent = if bus.is_hardware() {
                p.accent
            } else {
                p.success
            };
            let kind_lbl = if is_virt { "Virtual" } else { "Hardware" };
            let badge_tint = if is_virt { p.warn } else { accent };
            let dev_name =
                device_display_name(st.output_device_id.as_deref(), outputs, "System default");
            let readout = if pro {
                format_db(st.gain_db)
            } else {
                format_percent(st.gain_db)
            };
            let drag_name = title.clone();
            let drag_palette = *p;
            let drop_accent = p.accent;
            let hover_bg = p.bg_hover;
            div()
                .id(ElementId::Name(format!("rt-bus-row-{bus:?}").into()))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_inset)
                .flex()
                .items_center()
                .gap(px(10.0))
                .when_some(drag_col, |d, col| {
                    d.cursor_grab()
                        .on_drag(
                            DragMixColumn {
                                col,
                                name: drag_name,
                            },
                            move |drag, _, _, cx| {
                                drag_badge_view(drag.name.clone(), &drag_palette, cx)
                            },
                        )
                        .drag_over::<DragMixColumn>(move |style, dragged, _, _| {
                            if dragged.col != col {
                                style.border_2().border_color(drop_accent).bg(hover_bg)
                            } else {
                                style
                            }
                        })
                        .on_drop(cx.listener(move |view, dragged: &DragMixColumn, _, cx| {
                            view.reorder_mix_column_to(dragged.col, col, cx);
                        }))
                        .child(div().flex_none().opacity(0.5).child(icon(
                            GRIP_VERTICAL,
                            13.0,
                            p.text_muted,
                        )))
                })
                .child(div().size(px(8.0)).rounded(px(RADIUS_PILL)).bg(accent))
                .child(
                    div()
                        .w(px(150.0))
                        .flex_none()
                        .truncate()
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .w(px(82.0))
                        .flex_none()
                        .h(px(18.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(RADIUS_PILL))
                        .bg(alpha(badge_tint, 0.14))
                        .border_1()
                        .border_color(alpha(badge_tint, 0.30))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(badge_tint)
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
                        .hover(|s| s.bg(p.bg_hover).border_color(p.border_default))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .text_size(px(TEXT_CAPTION))
                                .text_color(p.text_primary)
                                .child(dev_name),
                        )
                        .child(icon(CHEVRON_DOWN, 11.0, p.text_secondary)),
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
                )
        };

        // Active output mixes in user-defined column order (shared with Matrix Mixer),
        // dynamically classified & filtered by All | Hardware | Virtual.
        let mut ordered_rows = div().flex().flex_col().gap(px(6.0));
        let mut shown_count = 0usize;
        for &col in &ordered_cols {
            let drag_col = show_reorder.then_some(col);
            match col {
                MixColumnId::Monitor => {
                    let is_virt = builtin_mix_is_virtual(
                        BananaBus::A1,
                        device_is_virtual(self.state.master.monitor.output_device_id.as_deref()),
                    );
                    if !matches_filter(is_virt) {
                        continue;
                    }
                    shown_count += 1;
                    let title = self.state.master.monitor_display_name().to_owned();
                    ordered_rows = ordered_rows.child(render_builtin_row(
                        BananaBus::A1,
                        title,
                        is_virt,
                        drag_col,
                        cx,
                    ));
                }
                MixColumnId::Stream => {
                    let is_virt = builtin_mix_is_virtual(
                        BananaBus::B1,
                        device_is_virtual(self.state.master.stream.output_device_id.as_deref()),
                    );
                    if !matches_filter(is_virt) {
                        continue;
                    }
                    shown_count += 1;
                    let title = self.state.master.stream_display_name().to_owned();
                    ordered_rows = ordered_rows.child(render_builtin_row(
                        BananaBus::B1,
                        title,
                        is_virt,
                        drag_col,
                        cx,
                    ));
                }
                MixColumnId::Custom { id } => {
                    if let Some(mix) = self.state.custom_mixes.iter().find(|m| m.id == id) {
                        let is_virt = mix.kind == MixKind::Virtual
                            || device_is_virtual(mix.output_device_id.as_deref());
                        if !matches_filter(is_virt) {
                            continue;
                        }
                        shown_count += 1;
                        ordered_rows = ordered_rows.child(
                            self.render_custom_mix_row(mix, is_virt, drag_col, outputs, pro, p, cx),
                        );
                    }
                }
            }
        }
        if shown_count == 0 {
            let empty_msg = match filter {
                MixKindFilter::Hardware => {
                    "No hardware mixes match this filter. Switch to All or assign a physical output."
                }
                MixKindFilter::Virtual => {
                    "No virtual mixes yet. Pick Virtual above and click + Add Mix (e.g. MicFX)."
                }
                MixKindFilter::All => "No active output mixes.",
            };
            ordered_rows = ordered_rows.child(
                div()
                    .px(px(14.0))
                    .py(px(16.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(p.bg_inset)
                    .text_size(px(TEXT_CAPTION))
                    .text_color(p.text_muted)
                    .child(empty_msg),
            );
        }

        let filter_pills = segmented(
            "rt-mix-filter",
            vec![
                ("All".into(), filter == MixKindFilter::All, filter_all),
                (
                    "Hardware".into(),
                    filter == MixKindFilter::Hardware,
                    filter_hw,
                ),
                (
                    "Virtual".into(),
                    filter == MixKindFilter::Virtual,
                    filter_virt,
                ),
            ],
            p,
            cx,
        );

        let shield_badge = self.engine_status.virtual_mic_isolated.then(|| {
            div()
                .h(px(22.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .rounded(px(RADIUS_PILL))
                .bg(alpha(p.success, 0.14))
                .border_1()
                .border_color(alpha(p.success, 0.35))
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.success)
                .child(icon(SHIELD_CHECK, 12.0, p.success))
                .child("Virtual Mic Screen-Share Shielded")
        });

        div()
            .p(px(20.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_subtle)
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
                                    .text_size(px(TEXT_SECTION))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Output Mixes"),
                            )
                            .children(shield_badge),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(filter_pills)
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .font_family(MONO_FONT_FAMILY)
                                    .font_features(tabular_nums())
                                    .text_color(p.text_muted)
                                    .child(format!(
                                        "{} / {} custom",
                                        self.state.custom_mixes.len(),
                                        MAX_CUSTOM_MIXES
                                    )),
                            ),
                    ),
            )
            .child(add_bar)
            .child(
                div()
                    .text_size(px(TEXT_CAPTION))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_muted)
                    .child(if show_reorder {
                        "Active Mix Order (drag rows to reorder across Matrix & Routing)"
                    } else {
                        "Filtered view (switch filter back to All to drag-reorder columns)"
                    }),
            )
            .child(ordered_rows)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_custom_mix_row(
        &self,
        mix: &CustomMixState,
        is_virt: bool,
        drag_col: Option<MixColumnId>,
        outputs: &[AudioDeviceInfo],
        pro: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mix_id = mix.id;
        let accent = parse_hex_color(&mix.color_accent, p.accent);
        let dev_name = crate::ui::layout::master_dock::custom_mix_device_label(
            mix.output_device_id.as_deref(),
            outputs,
        );
        let dev_assigned = dev_name != "Select device";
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

        let drag_name = mix.name.clone();
        let drag_palette = *p;
        let drop_accent = p.accent;
        let hover_bg = p.bg_hover;

        div()
            .id(ElementId::Name(format!("rt-mix-{mix_id}").into()))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .flex()
            .items_center()
            .gap(px(10.0))
            .when_some(drag_col, |d, col| {
                d.cursor_grab()
                    .on_drag(
                        DragMixColumn {
                            col,
                            name: drag_name,
                        },
                        move |drag, _, _, cx| drag_badge_view(drag.name.clone(), &drag_palette, cx),
                    )
                    .drag_over::<DragMixColumn>(move |style, dragged, _, _| {
                        if dragged.col != col {
                            style.border_2().border_color(drop_accent).bg(hover_bg)
                        } else {
                            style
                        }
                    })
                    .on_drop(cx.listener(move |view, dragged: &DragMixColumn, _, cx| {
                        view.reorder_mix_column_to(dragged.col, col, cx);
                    }))
                    .child(div().flex_none().opacity(0.5).child(icon(
                        GRIP_VERTICAL,
                        13.0,
                        p.text_muted,
                    )))
            })
            .child(div().size(px(8.0)).rounded(px(RADIUS_PILL)).bg(accent))
            .child(name_slot)
            .child(
                div()
                    .w(px(82.0))
                    .flex_none()
                    .h(px(18.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_PILL))
                    .bg(alpha(accent, 0.14))
                    .border_1()
                    .border_color(alpha(accent, 0.30))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(accent)
                    .child(if is_virt { "Virtual" } else { "Hardware" }),
            )
            .child(Self::popover_opener(
                div()
                    .id(ElementId::Name(format!("rt-mix-dev-{mix_id}").into()))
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
                    .hover(|s| s.bg(p.bg_hover).border_color(p.border_default))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(if dev_assigned {
                                p.text_primary
                            } else {
                                p.text_muted
                            })
                            .child(dev_name),
                    )
                    .child(icon(CHEVRON_DOWN, 11.0, p.text_secondary)),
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
                danger_icon_button(
                    ElementId::Name(format!("rt-mix-del-{mix_id}").into()),
                    TRASH,
                    p.text_muted,
                    p,
                )
                .size(px(26.0))
                .on_click(cx.listener(move |view, _, _, cx| view.delete_custom_mix(mix_id, cx))),
            )
    }

    fn render_routing_matrix(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let ordered_cols = self.state.ordered_visible_mix_columns();

        enum MatrixCol<'a> {
            Bus(BananaBus, String, f32),
            Custom(&'a CustomMixState),
        }

        let mut cols: Vec<MatrixCol<'_>> = Vec::new();
        for &col in &ordered_cols {
            match col {
                MixColumnId::Monitor => cols.push(MatrixCol::Bus(
                    BananaBus::A1,
                    self.state.master.monitor_display_name().to_owned(),
                    76.0,
                )),
                MixColumnId::Stream => cols.push(MatrixCol::Bus(
                    BananaBus::B1,
                    self.state.master.stream_display_name().to_owned(),
                    76.0,
                )),
                MixColumnId::Custom { id } => {
                    if let Some(mix) = self.state.custom_mixes.iter().find(|m| m.id == id) {
                        cols.push(MatrixCol::Custom(mix));
                    }
                }
            }
        }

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

        for col in &cols {
            match col {
                MatrixCol::Bus(bus, label, col_w) => {
                    let accent = if bus.is_hardware() {
                        p.accent
                    } else {
                        p.success
                    };
                    head = head.child(
                        div()
                            .w(px(*col_w))
                            .flex_none()
                            .px(px(4.0))
                            .truncate()
                            .text_center()
                            .text_size(px(TEXT_CAPTION))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(accent)
                            .child(label.clone()),
                    );
                }
                MatrixCol::Custom(mix) => {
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
            }
        }

        let table_w = 172.0
            + cols
                .iter()
                .map(|c| match c {
                    MatrixCol::Bus(_, _, w) => *w + 6.0,
                    MatrixCol::Custom(_) => 76.0 + 6.0,
                })
                .sum::<f32>();
        let mut rows = div()
            .flex_none()
            .min_w_full()
            .w(px(table_w))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(head);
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

            for col in &cols {
                match col {
                    MatrixCol::Bus(bus, _, col_w) => {
                        let bus = *bus;
                        let on = ch.bus_routes.get(bus);
                        let accent = if bus.is_hardware() {
                            p.accent
                        } else {
                            p.success
                        };
                        row = row.child(
                            div()
                                .w(px(*col_w))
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
                    MatrixCol::Custom(mix) => {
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
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.toggle_channel_custom_mix(ch_id, mix_id, !routed, cx);
                                    },
                                )),
                            ),
                        );
                    }
                }
            }
            rows = rows.child(row);
        }

        div()
            .p(px(20.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_subtle)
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
                    .flex()
                    .flex_row()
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
            let has_elgato = summary
                .available_sinks
                .iter()
                .any(|(_, prov)| *prov == VirtualSinkProvider::ElgatoWaveLink);
            let msg = if has_elgato {
                "Elgato Virtual Audio supports per-app isolation, but requires a bidirectional virtual cable like free VB-Cable (CABLE Input -> CABLE Output) to feed processed MicFX into Discord/OBS without Wave Link running."
            } else if has_sinks {
                "Detected virtual sinks support per-app isolation, but require a bidirectional virtual cable like free VB-Cable (CABLE Input -> CABLE Output) to feed processed MicFX into Discord/OBS."
            } else {
                "AudLink works right now in Zero-Driver mode (100% anti-cheat safe via Windows Process Loopback). Install free WHQL-signed VB-Cable to unlock full per-app isolation and 1-click Discord/OBS MicFX in 30 seconds for $0."
            };
            div()
                .p(px(12.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(alpha(p.warn, 0.08))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(p.text_secondary)
                        .child(msg),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            primary_button("rt-get-vbcable", "Get VB-Cable (Free)", p)
                                .h(px(28.0))
                                .on_click(
                                    cx.listener(|view, _, _, cx| view.open_vb_cable_page(cx)),
                                ),
                        )
                        .child(
                            button("rt-vad-refresh", Some(REFRESH), "Refresh Devices", p)
                                .on_click(cx.listener(|view, _, _, cx| view.refresh_devices(cx))),
                        ),
                )
        };

        div()
            .p(px(20.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border_subtle)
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
            .child(self.render_system_isolation_box(
                summary.recommended_system_output.as_ref().map(|(d, _)| d),
                p,
                cx,
            ))
            .child(companion)
    }

    /// Endpoint loopback of a dedicated default sink (isolated) vs process loopback of every
    /// app (unisolated, echoes apps already isolated to their own channels).
    fn render_system_isolation_box(
        &self,
        recommended: Option<&AudioDeviceInfo>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let isolated = self.system_loopback_is_isolated();
        let echo_risk = self.system_loopback_echo_risk();
        let tone = if isolated {
            p.success
        } else if echo_risk {
            p.warn
        } else {
            p.text_secondary
        };
        let (msg, action): (String, Option<gpui::AnyElement>) = if isolated {
            let default = self
                .devices
                .iter()
                .find(|d| d.direction == AudioDirection::Output && d.is_default)
                .map_or("a virtual sink", |d| d.name.as_str());
            (
                format!("Windows default output is {default}, so System Audio captures only apps playing there. Isolated apps like Discord never echo."),
                Some(
                    button("rt-sys-restore", Some(SPEAKER), "Restore Physical Default", p)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.restore_physical_windows_default(cx);
                        }))
                        .into_any_element(),
                ),
            )
        } else if let Some(sink) = recommended {
            let (id, name) = (sink.id.clone(), sink.name.clone());
            let lead = if echo_risk {
                "Echo risk: System Audio re-captures every app, including ones isolated to their own channels (Discord, games)."
            } else {
                "System Audio captures all apps (unisolated)."
            };
            (
                format!("{lead} Isolating makes {} the Windows default; My Mix stays on your headphones.", sink.name),
                Some(
                    primary_button("rt-sys-isolate", format!("Isolate System → {}", sink.name), p)
                        .h(px(28.0))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.isolate_system_audio(id.clone(), name.clone(), cx);
                        }))
                        .into_any_element(),
                ),
            )
        } else {
            (
                "System Audio captures all apps (unisolated). Add a virtual sink such as free VB-Cable to isolate it from per-app channels.".to_owned(),
                None,
            )
        };

        let mut header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon(if isolated { CHECK } else { SPEAKER }, 13.0, tone))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text_primary)
                            .child("System Audio Isolation (Zero-Echo)"),
                    ),
            );
        if let Some(action) = action {
            header = header.child(action);
        }
        div()
            .p(px(12.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(p.bg_inset)
            .border_1()
            .border_color(if isolated || echo_risk {
                alpha(tone, 0.45)
            } else {
                p.bg_subtle
            })
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header)
            .child(
                div()
                    .text_size(px(TEXT_CAPTION))
                    .text_color(p.text_secondary)
                    .child(msg),
            )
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

    #[test]
    fn builtin_mix_is_virtual_treats_b1_as_virtual_and_a1_by_device() {
        assert!(builtin_mix_is_virtual(BananaBus::B1, false));
        assert!(!builtin_mix_is_virtual(BananaBus::A1, false));
        assert!(builtin_mix_is_virtual(BananaBus::A1, true));
    }
}
