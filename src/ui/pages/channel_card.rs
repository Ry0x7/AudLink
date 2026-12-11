//! Channel cards (Vertical strip & Horizontal full-width card): real `.exe` app logos,
//! inline rename, live source picker + Isolated/Loopback badges, dual faders & live stereo
//! meters, Pro controls (dB, Mono, Solo, Link, Focusrite Input Mode), and opt-in Voicemeeter A1–B2.

use gpui::assets::IconName;
use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, Hsla, IntoElement, MouseButton,
};

use crate::domain::models::{
    AudioSource, BananaBus, ChannelKind, ChannelState, InputChannelMode, OutputBus, SpatialMode,
};
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{icon_button, slider, text_input, toggle_pill, TextFieldId};
use crate::ui::components::meter_bar::{horizontal_meter, vertical_meter};
use crate::ui::design::icons::{
    icon, BROADCAST, CHEVRON_DOWN, GAMEPAD, GLOBE, HEADPHONES, LINK, MICROPHONE, MORE, MUSIC,
    SHIELD_CHECK, SLIDERS, SPARKLES, SPEAKER, UNLINK, VOLUME, VOLUME_MUTED,
};
use crate::ui::design::theme::{alpha, Palette};
use crate::ui::design::tokens::{
    CARD_WIDTH_PRO_PX, CARD_WIDTH_SIMPLE_PX, RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL,
};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_BODY, TEXT_CAPTION, TEXT_CONTROL,
};
use crate::ui::model::{format_db, format_percent, gain_db_to_ratio, source_display_name};
use crate::ui::overlays::popovers::PopoverKind;
use crate::ui::pages::effects::is_hardware_input_channel;
use crate::ui::state::MixerView;

/// Icon + palette tint for a channel kind (badge background is the tint at low alpha).
pub(crate) fn kind_visual(kind: ChannelKind, p: &Palette) -> (IconName, Hsla) {
    match kind {
        ChannelKind::Mic => (MICROPHONE, p.accent),
        ChannelKind::Aux => (SLIDERS, p.accent),
        ChannelKind::VoiceChat => (HEADPHONES, p.success),
        ChannelKind::Browser => (GLOBE, p.success),
        ChannelKind::Game => (GAMEPAD, p.warn),
        ChannelKind::Sfx => (SPARKLES, p.warn),
        ChannelKind::Music => (MUSIC, p.text_secondary),
        ChannelKind::System => (SPEAKER, p.text_secondary),
        ChannelKind::Custom => (SLIDERS, p.text_secondary),
    }
}

pub(crate) fn kind_badge(kind: ChannelKind, size: f32, p: &Palette) -> Div {
    let (data, tint) = kind_visual(kind, p);
    let radius = (size * 0.24).clamp(5.0, 11.0);
    let icon_size = (size * 0.5).round().max(12.0);
    div()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(radius))
        .bg(alpha(tint, 0.14))
        .border_1()
        .border_color(alpha(tint, 0.30))
        .child(icon(data, icon_size, tint))
}

/// A blue dot marks a channel whose DSP, Spatial/8D, or VST/CLAP plugin chain is actively processing audio.
pub(crate) fn fx_active(ch: &ChannelState) -> bool {
    let d = &ch.dsp_chain;
    let builtin = !d.dsp_bypass
        && (d.eq.enabled
            || d.eq.high_pass.enabled
            || d.noise_suppression.enabled
            || d.de_esser.enabled
            || d.noise_gate.enabled
            || d.compressor.enabled
            || d.limiter.enabled
            || d.spatial.mode != SpatialMode::Off
            || ch.intellipan.enabled);
    builtin || ch.plugins.iter().any(|p| p.enabled)
}

fn eid(prefix: &str, ch: &ChannelState) -> ElementId {
    ElementId::Name(format!("{prefix}-{}", ch.id.0).into())
}

fn short_sink_name(raw: &str) -> String {
    let stripped = raw.split('(').next().unwrap_or(raw).trim();
    let compact = stripped
        .strip_prefix("Wave Link ")
        .or_else(|| stripped.strip_prefix("AudLink "))
        .unwrap_or(stripped)
        .trim();
    if compact.is_empty() {
        "Virtual".to_owned()
    } else {
        compact.to_owned()
    }
}

fn input_mode_label(mode: InputChannelMode) -> &'static str {
    match mode {
        InputChannelMode::MonoLeft => "Ch 1 (XLR)",
        InputChannelMode::MonoRight => "Ch 2",
        InputChannelMode::Stereo => "Stereo",
        InputChannelMode::MonoSum => "Mono",
    }
}

fn next_input_mode(mode: InputChannelMode) -> InputChannelMode {
    match mode {
        InputChannelMode::MonoLeft => InputChannelMode::MonoRight,
        InputChannelMode::MonoRight => InputChannelMode::Stereo,
        InputChannelMode::Stereo => InputChannelMode::MonoSum,
        InputChannelMode::MonoSum => InputChannelMode::MonoLeft,
    }
}

/// Renders an `Isolated` green shield pill (showing virtual sink name) or subtle `Loopback` badge.
fn app_isolation_badge(ch: &ChannelState, p: &Palette, show_sink: bool) -> Option<Div> {
    let AudioSource::Application {
        isolated_device_id,
        isolated_device_name,
        ..
    } = &ch.source
    else {
        return None;
    };
    if isolated_device_id.as_deref().is_some_and(|s| !s.is_empty()) {
        let label = match (show_sink, isolated_device_name.as_deref()) {
            (true, Some(name)) if !name.trim().is_empty() => {
                format!("Isolated · {}", short_sink_name(name))
            }
            _ => "Isolated".to_owned(),
        };
        Some(
            div()
                .flex_none()
                .h(px(18.0))
                .px(px(6.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .rounded(px(RADIUS_PILL))
                .bg(alpha(p.success, 0.14))
                .border_1()
                .border_color(alpha(p.success, 0.35))
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.success)
                .child(icon(SHIELD_CHECK, 10.5, p.success))
                .child(label),
        )
    } else {
        Some(
            div()
                .flex_none()
                .h(px(18.0))
                .px(px(6.0))
                .flex()
                .items_center()
                .rounded(px(RADIUS_PILL))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(p.bg_subtle)
                .text_size(px(10.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_muted)
                .child("Loopback"),
        )
    }
}

impl MixerView {
    /// Classic vertical studio fader strip card.
    pub(crate) fn render_channel_card(
        &self,
        ch: &ChannelState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette();
        let pro = self.is_pro();
        let vm = self.is_voicemeeter();
        let id = ch.id;
        let selected = self.selected_channel == Some(id);
        let reading = self.reading_for_channel(id);
        let renaming = self.focused_field == Some(TextFieldId::ChannelRename(id));

        let name_slot: gpui::AnyElement = if renaming {
            div()
                .flex_1()
                .min_w(px(0.0))
                .child(text_input(
                    eid("ch-rename", ch),
                    TextFieldId::ChannelRename(id),
                    &self.rename_draft,
                    "Channel name",
                    None,
                    true,
                    &p,
                    cx,
                ))
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(TEXT_BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .child(ch.name.clone())
                .into_any_element()
        };

        let header = div()
            .flex()
            .items_center()
            .gap(px(9.0))
            .child(channel_avatar(ch, 44.0, &p))
            .child(name_slot)
            .child(Self::popover_opener(
                icon_button(eid("ch-more", ch), MORE, p.text_secondary, &p),
                PopoverKind::ChannelMenu(id),
                cx,
            ));

        let source_label = source_display_name(&ch.source, &self.devices);
        let is_app_bound = matches!(ch.source, AudioSource::Application { .. });
        let is_unassigned = matches!(ch.source, AudioSource::None);
        let iso_badge = app_isolation_badge(ch, &p, false);
        let source_pill = Self::popover_opener(
            div()
                .id(eid("ch-source", ch))
                .h(px(28.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .gap(px(5.0))
                .rounded(px(RADIUS_CONTROL))
                .bg(p.bg_inset)
                .border_1()
                .border_color(if is_app_bound {
                    alpha(p.success, 0.35)
                } else {
                    p.bg_subtle
                })
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover))
                .when(is_app_bound, |d| {
                    d.child(
                        div()
                            .size(px(6.0))
                            .flex_none()
                            .rounded(px(RADIUS_PILL))
                            .bg(p.success),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(if is_unassigned {
                            p.text_muted
                        } else {
                            p.text_secondary
                        })
                        .child(source_label),
                )
                .children(iso_badge)
                .child(icon(CHEVRON_DOWN, 11.0, p.text_muted)),
            PopoverKind::ChannelSource(id),
            cx,
        );

        let faders = div()
            .flex_1()
            .min_h(px(128.0))
            .flex()
            .flex_row()
            .justify_center()
            .gap(px(6.0))
            .child(self.render_fader(ch, OutputBus::Monitor, &p, cx))
            .child(
                div()
                    .flex_none()
                    .h_full()
                    .pt(px(42.0))
                    .pb(px(64.0))
                    .child(vertical_meter(reading, &p)),
            )
            .child(self.render_fader(ch, OutputBus::Stream, &p, cx));

        // Opt-in Voicemeeter 5-bus toggles (ONLY shown when `settings.voicemeeter_mode == true`)
        let vm_buses = vm.then(|| {
            let mut buses = div().flex().justify_between().gap(px(3.0));
            for bus in BananaBus::ALL {
                let accent = if bus.is_hardware() {
                    p.accent
                } else {
                    p.success
                };
                buses = buses.child(
                    toggle_pill(
                        ElementId::Name(format!("ch-bus-{bus:?}-{}", id.0).into()),
                        format!("{bus:?}"),
                        ch.bus_routes.get(bus),
                        accent,
                        &p,
                    )
                    .min_w(px(32.0))
                    .px(px(6.0))
                    .on_click(
                        cx.listener(move |view, _, _, cx| view.toggle_channel_bus(id, bus, cx)),
                    ),
                );
            }
            buses
        });

        // Pro strip controls: Mono + Solo + Focusrite Input Mode (on Mic/HW input)
        let pro_section = (pro || vm).then(|| {
            let cur_mode = ch.input_mode;
            let hw_in_pill = (pro && is_hardware_input_channel(ch)).then(|| {
                toggle_pill(
                    eid("ch-inmode", ch),
                    input_mode_label(cur_mode),
                    cur_mode == InputChannelMode::MonoLeft,
                    p.accent,
                    &p,
                )
                .w_full()
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.set_channel_input_mode(id, next_input_mode(cur_mode), cx);
                }))
            });

            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .pt(px(8.0))
                .border_t_1()
                .border_color(p.bg_subtle)
                .children(vm_buses)
                .children(hw_in_pill)
                .when(pro, |d| {
                    d.child(
                        div()
                            .flex()
                            .gap(px(6.0))
                            .child(
                                toggle_pill(eid("ch-mono", ch), "Mono", ch.mono, p.accent, &p)
                                    .flex_1()
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.toggle_channel_mono(id, cx)
                                    })),
                            )
                            .child(
                                toggle_pill(eid("ch-solo", ch), "Solo", ch.solo, p.warn, &p)
                                    .flex_1()
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.toggle_channel_solo(id, cx)
                                    })),
                            ),
                    )
                })
        });

        let footer = self.render_strip_footer(ch, pro, &p, cx);

        div()
            .id(eid("ch-card", ch))
            .flex_none()
            .w(px(if pro || vm {
                CARD_WIDTH_PRO_PX
            } else {
                CARD_WIDTH_SIMPLE_PX
            }))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(12.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if selected { p.accent } else { p.border_default })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _, cx| view.select_channel(id, cx)),
            )
            .child(header)
            .child(source_pill)
            .child(faders)
            .children(pro_section)
            .child(footer)
    }

    /// Sleek stacked full-width horizontal channel card (centered max-width 1120px on wide monitors).
    pub(crate) fn render_horizontal_channel_card(
        &self,
        ch: &ChannelState,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette();
        let pro = self.is_pro();
        let vm = self.is_voicemeeter();
        let id = ch.id;
        let selected = self.selected_channel == Some(id);
        let reading = self.reading_for_channel(id);
        let renaming = self.focused_field == Some(TextFieldId::ChannelRename(id));

        let name_slot: gpui::AnyElement = if renaming {
            div()
                .w(px(160.0))
                .child(text_input(
                    eid("hch-rename", ch),
                    TextFieldId::ChannelRename(id),
                    &self.rename_draft,
                    "Channel name",
                    None,
                    true,
                    &p,
                    cx,
                ))
                .into_any_element()
        } else {
            div()
                .truncate()
                .text_size(px(TEXT_BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .child(ch.name.clone())
                .into_any_element()
        };

        let source_label = source_display_name(&ch.source, &self.devices);
        let iso_badge = app_isolation_badge(ch, &p, true);

        let identity_col = div()
            .w(px(240.0))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(channel_avatar(ch, 46.0, &p))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().flex_1().min_w(px(0.0)).child(name_slot))
                            .children(iso_badge),
                    )
                    .child(Self::popover_opener(
                        div()
                            .id(eid("hch-source", ch))
                            .h(px(20.0))
                            .px(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .rounded(px(5.0))
                            .bg(p.bg_inset)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.bg_hover))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate()
                                    .text_size(px(10.5))
                                    .text_color(p.text_secondary)
                                    .child(source_label),
                            )
                            .child(icon(CHEVRON_DOWN, 10.0, p.text_muted)),
                        PopoverKind::ChannelSource(id),
                        cx,
                    )),
            );

        // Horizontal fader rows: My Mix + Stream + live stereo meter
        let mut h_bus_row = |bus: OutputBus| {
            let (gain, muted, routed, icon_data, accent, lbl, tag) = match bus {
                OutputBus::Monitor => (
                    ch.monitor_gain_db,
                    ch.monitor_muted,
                    ch.route_to_monitor,
                    HEADPHONES,
                    p.accent,
                    if vm { "A1" } else { "My Mix" },
                    "mon",
                ),
                OutputBus::Stream => (
                    ch.stream_gain_db,
                    ch.stream_muted,
                    ch.route_to_stream,
                    BROADCAST,
                    p.success,
                    if vm { "B1" } else { "Stream" },
                    "str",
                ),
            };
            let readout = if pro {
                format_db(gain)
            } else {
                format_percent(gain)
            };
            let banana = BananaBus::from(bus);
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .id(ElementId::Name(format!("hch-rt-{tag}-{}", id.0).into()))
                        .w(px(64.0))
                        .h(px(22.0))
                        .px(px(6.0))
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .rounded(px(RADIUS_PILL))
                        .bg(if routed {
                            alpha(accent, 0.14)
                        } else {
                            p.bg_inset
                        })
                        .border_1()
                        .border_color(if routed {
                            alpha(accent, 0.35)
                        } else {
                            p.bg_subtle
                        })
                        .cursor_pointer()
                        .hover(|s| s.bg(p.bg_hover))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_channel_bus(id, banana, cx);
                        }))
                        .child(icon(
                            icon_data,
                            14.0,
                            if routed { accent } else { p.text_muted },
                        ))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if routed { p.text_primary } else { p.text_muted })
                                .child(lbl),
                        ),
                )
                .child(div().flex_1().min_w(px(100.0)).child(slider(
                    ElementId::Name(format!("hch-fdr-{tag}-{}", id.0).into()),
                    false,
                    gain_db_to_ratio(gain),
                    if muted || !routed {
                        p.text_muted
                    } else {
                        accent
                    },
                    &p,
                    cx,
                    move |view, input, cx| view.channel_slider_input(id, bus, input, cx),
                )))
                .child(
                    div()
                        .id(ElementId::Name(format!("hch-val-{tag}-{}", id.0).into()))
                        .w(px(48.0))
                        .flex_none()
                        .text_right()
                        .text_size(px(TEXT_CAPTION))
                        .font_family(MONO_FONT_FAMILY)
                        .font_features(tabular_nums())
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if muted || !routed {
                            p.text_muted
                        } else {
                            p.text_primary
                        })
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.set_channel_gain(id, bus, 0.0, cx);
                        }))
                        .child(readout),
                )
                .child(
                    icon_button(
                        ElementId::Name(format!("hch-mute-{tag}-{}", id.0).into()),
                        if muted { VOLUME_MUTED } else { VOLUME },
                        if muted { p.danger } else { p.text_secondary },
                        &p,
                    )
                    .size(px(24.0))
                    .when(muted, |d| d.bg(alpha(p.danger, 0.14)))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.toggle_channel_mute(id, bus, cx);
                    })),
                )
        };

        let sliders_col = div()
            .flex_1()
            .min_w(px(220.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(h_bus_row(OutputBus::Monitor))
            .child(h_bus_row(OutputBus::Stream))
            .child(horizontal_meter(reading, &p));

        let cur_mode = ch.input_mode;
        let fx_on = fx_active(ch);
        let plug_count = ch.plugins.iter().filter(|pl| pl.enabled).count();
        let fx_label = if plug_count > 0 {
            format!("FX · {plug_count}")
        } else {
            "FX".to_owned()
        };

        let controls_col = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.0))
            .when(vm, |d| {
                let mut pills = div().flex().items_center().gap(px(3.0));
                for bus in [BananaBus::A2, BananaBus::A3, BananaBus::B2] {
                    let accent = if bus.is_hardware() {
                        p.accent
                    } else {
                        p.success
                    };
                    pills = pills.child(
                        toggle_pill(
                            ElementId::Name(format!("hch-bus-{bus:?}-{}", id.0).into()),
                            format!("{bus:?}"),
                            ch.bus_routes.get(bus),
                            accent,
                            &p,
                        )
                        .px(px(6.0))
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.toggle_channel_bus(id, bus, cx);
                        })),
                    );
                }
                d.child(pills)
            })
            .when(pro && is_hardware_input_channel(ch), |d| {
                d.child(
                    toggle_pill(
                        eid("hch-inmode", ch),
                        input_mode_label(cur_mode),
                        cur_mode == InputChannelMode::MonoLeft,
                        p.accent,
                        &p,
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.set_channel_input_mode(id, next_input_mode(cur_mode), cx);
                    })),
                )
            })
            .when(pro, |d| {
                d.child(
                    toggle_pill(eid("hch-mono", ch), "Mono", ch.mono, p.accent, &p).on_click(
                        cx.listener(move |view, _, _, cx| view.toggle_channel_mono(id, cx)),
                    ),
                )
                .child(
                    toggle_pill(eid("hch-solo", ch), "Solo", ch.solo, p.warn, &p).on_click(
                        cx.listener(move |view, _, _, cx| view.toggle_channel_solo(id, cx)),
                    ),
                )
                .child(
                    icon_button(
                        eid("hch-link", ch),
                        if ch.linked_faders { LINK } else { UNLINK },
                        if ch.linked_faders {
                            p.accent
                        } else {
                            p.text_muted
                        },
                        &p,
                    )
                    .size(px(26.0))
                    .on_click(cx.listener(move |view, _, _, cx| view.toggle_channel_link(id, cx))),
                )
            })
            .child(
                div()
                    .id(eid("hch-fx", ch))
                    .h(px(28.0))
                    .px(px(11.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .rounded(px(RADIUS_PILL))
                    .bg(if fx_on {
                        alpha(p.accent, 0.14)
                    } else {
                        p.bg_elevated
                    })
                    .border_1()
                    .border_color(if fx_on {
                        alpha(p.accent, 0.4)
                    } else {
                        p.border_subtle
                    })
                    .text_size(px(TEXT_CAPTION))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if fx_on { p.accent } else { p.text_primary })
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.open_effects_for_channel(id, cx);
                    }))
                    .child(icon(
                        SPARKLES,
                        16.0,
                        if fx_on { p.accent } else { p.text_secondary },
                    ))
                    .child(fx_label)
                    .when(fx_on, |d| {
                        d.child(div().size(px(5.5)).rounded(px(RADIUS_PILL)).bg(p.accent))
                    }),
            )
            .child(Self::popover_opener(
                icon_button(eid("hch-more", ch), MORE, p.text_secondary, &p).size(px(26.0)),
                PopoverKind::ChannelMenu(id),
                cx,
            ));

        div()
            .id(eid("hch-card", ch))
            .flex_none()
            .w_full()
            .px(px(16.0))
            .py(px(14.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if selected { p.accent } else { p.border_default })
            .flex()
            .items_center()
            .gap(px(14.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _, cx| view.select_channel(id, cx)),
            )
            .child(identity_col)
            .child(sliders_col)
            .child(controls_col)
    }

    fn render_strip_footer(
        &self,
        ch: &ChannelState,
        pro: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let fx_on = fx_active(ch);
        let plug_count = ch.plugins.iter().filter(|pl| pl.enabled).count();
        let fx_label = if plug_count > 0 {
            format!("FX · {plug_count}")
        } else {
            "FX".to_owned()
        };

        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .when(pro, |d| {
                d.child(
                    icon_button(
                        eid("ch-link", ch),
                        if ch.linked_faders { LINK } else { UNLINK },
                        if ch.linked_faders {
                            p.accent
                        } else {
                            p.text_muted
                        },
                        p,
                    )
                    .on_click(cx.listener(move |view, _, _, cx| view.toggle_channel_link(id, cx))),
                )
            })
            .child(
                div()
                    .id(eid("ch-fx", ch))
                    .flex_1()
                    .h(px(28.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .rounded(px(RADIUS_PILL))
                    .bg(if fx_on {
                        alpha(p.accent, 0.14)
                    } else {
                        p.bg_elevated
                    })
                    .border_1()
                    .border_color(if fx_on {
                        alpha(p.accent, 0.4)
                    } else {
                        p.border_subtle
                    })
                    .text_size(px(TEXT_CONTROL))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if fx_on { p.accent } else { p.text_primary })
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.open_effects_for_channel(id, cx);
                    }))
                    .child(icon(
                        SPARKLES,
                        16.0,
                        if fx_on { p.accent } else { p.text_secondary },
                    ))
                    .child(fx_label)
                    .when(fx_on, |d| {
                        d.child(div().size(px(6.0)).rounded(px(RADIUS_PILL)).bg(p.accent))
                    }),
            )
    }

    fn render_fader(
        &self,
        ch: &ChannelState,
        bus: OutputBus,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let pro = self.is_pro();
        let vm = self.is_voicemeeter();
        let (gain, muted, bus_icon, accent, caption, tag) = match bus {
            OutputBus::Monitor => (
                ch.monitor_gain_db,
                ch.monitor_muted,
                HEADPHONES,
                p.accent,
                if vm { "A1" } else { "My Mix" },
                "mon",
            ),
            OutputBus::Stream => (
                ch.stream_gain_db,
                ch.stream_muted,
                BROADCAST,
                p.success,
                if vm { "B1" } else { "Stream" },
                "str",
            ),
        };
        let fill = if muted { p.text_muted } else { accent };
        let readout = if pro {
            format_db(gain)
        } else {
            format_percent(gain)
        };

        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(6.0))
            .child(icon(
                bus_icon,
                18.0,
                if muted { p.text_muted } else { accent },
            ))
            .child(
                div()
                    .h(px(14.0))
                    .text_size(px(TEXT_CAPTION))
                    .text_color(p.text_muted)
                    .child(caption),
            )
            .child(div().flex_1().min_h(px(0.0)).child(slider(
                ElementId::Name(format!("ch-fdr-{tag}-{}", id.0).into()),
                true,
                gain_db_to_ratio(gain),
                fill,
                p,
                cx,
                move |view, input, cx| view.channel_slider_input(id, bus, input, cx),
            )))
            .child(
                div()
                    .id(ElementId::Name(format!("ch-val-{tag}-{}", id.0).into()))
                    .h(px(16.0))
                    .text_size(px(TEXT_CONTROL))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if muted { p.text_muted } else { p.text_primary })
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(
                        cx.listener(move |view, _, _, cx| view.set_channel_gain(id, bus, 0.0, cx)),
                    )
                    .child(readout),
            )
            .child(
                icon_button(
                    ElementId::Name(format!("ch-mute-{tag}-{}", id.0).into()),
                    if muted { VOLUME_MUTED } else { VOLUME },
                    if muted { p.danger } else { p.text_secondary },
                    p,
                )
                .when(muted, |d| d.bg(alpha(p.danger, 0.14)))
                .on_click(cx.listener(move |view, _, _, cx| view.toggle_channel_mute(id, bus, cx))),
            )
    }
}
