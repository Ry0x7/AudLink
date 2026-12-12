//! Console channel strips (Vertical studio strip & Horizontal single-row rack strip):
//! Voicemeeter-inspired tactile mix route pills, 1 master hardware fader + live stereo VU meter
//! per strip, on-demand per-mix Trims popover, inline rename, source picker, and Pro controls.

use gpui::assets::IconName;
use gpui::{
    div, prelude::*, px, relative, Context, Div, ElementId, FontWeight, Hsla, IntoElement,
    MouseButton, MouseDownEvent,
};

use crate::domain::models::{
    AudioSource, ChannelKind, ChannelState, InputChannelMode, MixColumnId, SpatialMode,
};
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{
    console_fader, drag_badge_view, icon_button, icon_button_raw, text_input, toggle_pill,
    DragChannel, TextFieldId,
};
use crate::ui::components::live_meters::{MeterKey, MeterSource, PeakBadgeVariant};
use crate::ui::design::icons::{
    icon, BROADCAST, CHEVRON_DOWN, GAMEPAD, GLOBE, GRIP_VERTICAL, HEADPHONES, IEM_EARPHONE, LINK,
    MICROPHONE, MORE, MUSIC, SHIELD_CHECK, SLIDERS, SPARKLES, SPEAKER, UNLINK, VOLUME,
    VOLUME_MUTED,
};
use crate::ui::design::theme::{alpha, parse_hex_color, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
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

/// A dot marks a channel whose DSP, Spatial/8D, or VST/CLAP plugin chain is actively processing audio.
pub(crate) fn fx_active(ch: &ChannelState) -> bool {
    let d = &ch.dsp_chain;
    let builtin = !d.dsp_bypass
        && (d.anti_feedback.enabled
            || d.eq.enabled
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

fn input_mode_label(mode: InputChannelMode) -> &'static str {
    match mode {
        InputChannelMode::MonoLeft => "Ch 1",
        InputChannelMode::MonoRight => "Ch 2",
        InputChannelMode::Stereo => "St",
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

fn is_isolated_app(ch: &ChannelState) -> bool {
    matches!(
        &ch.source,
        AudioSource::Application {
            isolated_device_id: Some(id),
            ..
        } if !id.is_empty()
    )
}

impl MixerView {
    /// Resolves `(display_label, icon, accent, element_tag)` for any mix column in exact Matrix parity.
    pub(crate) fn mix_column_meta(
        &self,
        col: MixColumnId,
        p: &Palette,
    ) -> (String, IconName, Hsla, String) {
        match col {
            MixColumnId::Monitor => (
                self.state.master.monitor_display_name().to_owned(),
                if self.has_secondary_speakers() {
                    IEM_EARPHONE
                } else {
                    HEADPHONES
                },
                p.accent,
                "mon".to_owned(),
            ),
            MixColumnId::Stream => (
                self.state.master.stream_display_name().to_owned(),
                BROADCAST,
                p.success,
                "str".to_owned(),
            ),
            MixColumnId::Custom { id } => {
                if let Some(mix) = self.state.custom_mixes.iter().find(|m| m.id == id) {
                    (
                        mix.name.clone(),
                        SLIDERS,
                        parse_hex_color(&mix.color_accent, p.accent),
                        id.to_string(),
                    )
                } else {
                    ("Mix".to_owned(), SLIDERS, p.accent, id.to_string())
                }
            }
        }
    }

    /// Tactile Voicemeeter-style illuminated mix assignment button:
    /// - Left-click toggles routing (`toggle_channel_mix_route`)
    /// - Right-click toggles individual per-mix mute when routed (`toggle_channel_mix_mute`)
    fn render_mix_route_chip(
        &self,
        prefix: &str,
        ch: &ChannelState,
        col: MixColumnId,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let id = ch.id;
        let (lbl, _icon_data, accent, tag) = self.mix_column_meta(col, p);
        let routed = ch.is_routed_to_mix(col);
        let muted = ch.is_muted_in_mix(col);

        let (bg, border, text_col) = if routed && muted {
            (alpha(p.danger, 0.14), alpha(p.danger, 0.45), p.danger)
        } else if routed {
            (alpha(accent, 0.18), alpha(accent, 0.55), p.text_primary)
        } else {
            (p.bg_inset, p.border_subtle, p.text_muted)
        };
        let hover_bg = if routed && muted {
            alpha(p.danger, 0.22)
        } else if routed {
            alpha(accent, 0.26)
        } else {
            p.bg_hover
        };

        div()
            .id(ElementId::Name(format!("{prefix}-{tag}-{}", id.0).into()))
            .h(px(22.0))
            .px(px(6.0))
            .min_w(px(0.0))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .rounded(px(RADIUS_CONTROL - 1.0))
            .bg(bg)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |view, _, _, cx| {
                    cx.stop_propagation();
                    if view.channel(id).is_some_and(|c| c.is_routed_to_mix(col)) {
                        view.toggle_channel_mix_mute(id, col, cx);
                    } else {
                        view.set_channel_mix_routed(id, col, true, cx);
                    }
                }),
            )
            .on_click(cx.listener(move |view, _, _, cx| {
                view.toggle_channel_mix_route(id, col, cx);
            }))
            .map(|d| {
                if routed && muted {
                    d.child(icon(VOLUME_MUTED, 10.5, p.danger))
                } else {
                    d.child(
                        div()
                            .size(px(if routed { 5.5 } else { 4.5 }))
                            .flex_none()
                            .rounded(px(RADIUS_PILL))
                            .bg(if routed {
                                accent
                            } else {
                                alpha(p.text_muted, 0.40)
                            }),
                    )
                }
            })
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .whitespace_nowrap()
                    .text_size(px(10.5))
                    .font_weight(if routed {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(text_col)
                    .child(lbl),
            )
    }

    /// On-demand per-mix trims trigger button (`SLIDERS`), showing a subtle dot whenever the
    /// channel's routed mixes have custom per-mix dB offsets or partial mutes.
    fn render_trims_trigger(
        &self,
        id_str: ElementId,
        ch: &ChannelState,
        visible_mixes: &[MixColumnId],
        size_px: f32,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = ch.id;
        let has_offsets = ch.has_custom_mix_offsets(visible_mixes);
        let popover_open =
            matches!(self.popover, Some((PopoverKind::ChannelTrims(cid), _)) if cid == id);
        let active = has_offsets || popover_open;

        Self::popover_opener(
            div()
                .id(id_str)
                .relative()
                .flex_none()
                .size(px(size_px))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(RADIUS_CONTROL))
                .bg(if popover_open {
                    alpha(p.accent, 0.20)
                } else if has_offsets {
                    alpha(p.accent, 0.12)
                } else {
                    p.bg_elevated
                })
                .border_1()
                .border_color(if active {
                    alpha(p.accent, 0.45)
                } else {
                    p.border_subtle
                })
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover))
                .child(icon(
                    SLIDERS,
                    14.0,
                    if active { p.accent } else { p.text_secondary },
                ))
                .when(has_offsets, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(3.0))
                            .right(px(3.0))
                            .size(px(5.0))
                            .rounded(px(RADIUS_PILL))
                            .bg(p.accent),
                    )
                }),
            PopoverKind::ChannelTrims(id),
            cx,
        )
    }

    /// Tactile Vertical Console strip (Voicemeeter-inspired): compact header, source selector,
    /// illuminated mix route chips, recessed 1-fader + stereo VU meter well, Mute All + Trims,
    /// Pro strip tools, and FX pill.
    pub(crate) fn render_channel_card(
        &self,
        ch: &ChannelState,
        card_width: f32,
        visible_mixes: &[MixColumnId],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette();
        let pro = self.is_pro();
        let id = ch.id;
        let selected = self.selected_channel == Some(id);
        let has_routes = ch.has_any_routed_mix(visible_mixes);
        let all_muted = ch.all_routed_muted(visible_mixes);
        let master_gain = ch.master_fader_gain_db(visible_mixes);
        let ch_accent = parse_hex_color(&ch.color_accent, p.accent);
        let fader_fill = if !has_routes {
            alpha(p.text_muted, 0.35)
        } else if all_muted {
            alpha(p.danger, 0.55)
        } else {
            ch_accent
        };
        let notch_color = if !has_routes {
            p.text_muted
        } else if all_muted {
            p.danger
        } else {
            ch_accent
        };

        let renaming = self.focused_field == Some(TextFieldId::ChannelRename(id))
            && !matches!(self.popover, Some((PopoverKind::ChannelMenu(_), _)));
        let ch_name = ch.name.clone();
        let drag_name = ch_name.clone();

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
            let dbl_name = ch_name.clone();
            div()
                .id(eid("ch-name", ch))
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(TEXT_CONTROL))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, ev: &MouseDownEvent, window, cx| {
                        if ev.click_count >= 2 {
                            cx.stop_propagation();
                            window.focus(&view.focus_handle, cx);
                            view.start_channel_rename(id, &dbl_name, cx);
                        }
                    }),
                )
                .child(ch_name)
                .into_any_element()
        };

        let header = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .cursor_grab()
            .child(
                div()
                    .flex_none()
                    .opacity(0.4)
                    .child(icon(GRIP_VERTICAL, 11.0, p.text_muted)),
            )
            .child(channel_avatar(ch, 30.0, &p))
            .child(name_slot)
            .child(Self::popover_opener(
                icon_button_raw(eid("ch-more", ch), MORE, p.text_secondary, &p).size(px(22.0)),
                PopoverKind::ChannelMenu(id),
                cx,
            ));

        let source_label = source_display_name(&ch.source, &self.devices);
        let is_app_bound = matches!(ch.source, AudioSource::Application { .. });
        let is_unassigned = matches!(ch.source, AudioSource::None);
        let isolated = is_isolated_app(ch);

        let source_pill = Self::popover_opener(
            div()
                .id(eid("ch-source", ch))
                .flex_1()
                .min_w(px(0.0))
                .h(px(24.0))
                .px(px(6.0))
                .flex()
                .items_center()
                .gap(px(4.0))
                .rounded(px(RADIUS_CONTROL - 1.0))
                .bg(p.bg_inset)
                .border_1()
                .border_color(if is_app_bound {
                    alpha(p.success, 0.30)
                } else {
                    p.border_subtle
                })
                .cursor_pointer()
                .hover(|s| s.bg(p.bg_hover))
                .when(is_app_bound, |d| {
                    d.child(
                        div()
                            .size(px(5.0))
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
                        .text_size(px(10.5))
                        .text_color(if is_unassigned {
                            p.text_muted
                        } else {
                            p.text_secondary
                        })
                        .child(source_label),
                )
                .when(isolated, |d| d.child(icon(SHIELD_CHECK, 10.5, p.success)))
                .child(icon(CHEVRON_DOWN, 10.0, p.text_muted)),
            PopoverKind::ChannelSource(id),
            cx,
        );

        let cur_mode = ch.input_mode;
        let source_row = div()
            .h(px(24.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(source_pill)
            .when(pro && is_hardware_input_channel(ch), |d| {
                d.child(
                    toggle_pill(
                        eid("ch-inmode", ch),
                        input_mode_label(cur_mode),
                        cur_mode == InputChannelMode::MonoLeft,
                        p.accent,
                        &p,
                    )
                    .h(px(24.0))
                    .px(px(6.0))
                    .rounded(px(RADIUS_CONTROL - 1.0))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.set_channel_input_mode(id, next_input_mode(cur_mode), cx);
                    })),
                )
            });

        // Voicemeeter-style illuminated mix assignment grid (2 buttons per row).
        let mut route_grid = div().flex().flex_col().gap(px(4.0));
        for pair in visible_mixes.chunks(2) {
            let mut row = div().flex().items_center().gap(px(4.0));
            for &col in pair {
                row = row.child(
                    self.render_mix_route_chip("ch-rt", ch, col, &p, cx)
                        .flex_1(),
                );
            }
            route_grid = route_grid.child(row);
        }

        // Recessed hardware fader well: taper-aligned dB ticks + 1 tall console fader + VU bezel.
        let live_v_meter = self.meter_cache.live_meter(
            MeterKey::ChannelVertical(id),
            MeterSource::Channel(id),
            true,
            cx,
        );
        let mut scale_inner = div()
            .relative()
            .size_full()
            .text_size(px(8.5))
            .font_family(MONO_FONT_FAMILY)
            .font_features(tabular_nums());
        for (label, db, emphasize) in [
            ("+12", 12.0_f32, false),
            ("0", 0.0_f32, true),
            ("-12", -12.0_f32, false),
            ("-24", -24.0_f32, false),
            ("-48", -48.0_f32, false),
            ("-∞", -96.0_f32, false),
        ] {
            let ratio = gain_db_to_ratio(db);
            scale_inner = scale_inner.child(
                div()
                    .absolute()
                    .right_0()
                    .bottom(relative(ratio))
                    .mb(px(-5.0))
                    .text_color(if emphasize {
                        p.text_secondary
                    } else {
                        alpha(p.text_muted, 0.72)
                    })
                    .font_weight(if emphasize {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .child(label),
            );
        }
        let scale_ticks = div()
            .flex_none()
            .w(px(22.0))
            .h_full()
            .py(px(7.0))
            .child(scale_inner);

        let meter_bezel = div()
            .flex_none()
            .h_full()
            .px(px(3.0))
            .py(px(5.0))
            .rounded(px(4.0))
            .bg(p.bg_canvas)
            .border_1()
            .border_color(p.border_subtle)
            .child(live_v_meter);

        let fader_well = div()
            .flex_1()
            .min_h(px(148.0))
            .w_full()
            .px(px(8.0))
            .py(px(10.0))
            .rounded(px(RADIUS_CONTROL + 2.0))
            .bg(p.bg_inset)
            .border_1()
            .border_color(p.border_subtle)
            .flex()
            .flex_row()
            .items_stretch()
            .justify_center()
            .gap(px(9.0))
            .child(scale_ticks)
            .child(div().h_full().child(console_fader(
                eid("ch-master-fdr", ch),
                true,
                gain_db_to_ratio(master_gain),
                gain_db_to_ratio(0.0),
                fader_fill,
                notch_color,
                &p,
                cx,
                move |view, input, cx| view.channel_master_slider_input(id, input, cx),
            )))
            .child(meter_bezel);

        // Readout + Mute All + Per-Mix Trims popover trigger
        let readout = if !has_routes {
            "—".to_owned()
        } else if pro {
            format_db(master_gain)
        } else {
            format_percent(master_gain)
        };

        let mute_all_btn = div()
            .id(eid("ch-mute-all", ch))
            .flex_none()
            .size(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_CONTROL))
            .bg(if all_muted {
                p.muted_surface
            } else {
                p.bg_elevated
            })
            .border_1()
            .border_color(if all_muted {
                p.muted_border
            } else {
                p.border_subtle
            })
            .when(!has_routes, |d| d.opacity(0.45))
            .cursor_pointer()
            .hover(|s| {
                s.bg(if all_muted {
                    alpha(p.danger, 0.24)
                } else {
                    p.bg_hover
                })
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| {
                if view.channel(id).is_some_and(|c| {
                    c.has_any_routed_mix(&view.state.ordered_visible_mix_columns())
                }) {
                    view.toggle_channel_mute_all(id, cx);
                }
            }))
            .child(icon(
                if all_muted { VOLUME_MUTED } else { VOLUME },
                14.0,
                if all_muted {
                    p.danger
                } else {
                    p.text_secondary
                },
            ));

        let level_bar = div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(mute_all_btn)
            .child(
                div()
                    .id(eid("ch-master-val", ch))
                    .flex_1()
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_CONTROL))
                    .bg(p.bg_inset)
                    .border_1()
                    .border_color(p.border_subtle)
                    .text_size(px(TEXT_CAPTION))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if !has_routes || all_muted {
                        p.text_muted
                    } else {
                        p.text_primary
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.select_channel(id, cx);
                        view.reset_channel_volumes(id, cx);
                    }))
                    .child(readout),
            )
            .child(self.render_trims_trigger(eid("ch-trims", ch), ch, visible_mixes, 26.0, &p, cx));

        // Compact Pro controls (Mono / Solo / Phase + Trim / Pan / Peak)
        let cur_trim = ch.input_gain_db;
        let cur_pan = ch.pan;
        let pan_label = if cur_pan.abs() < 0.04 {
            "C".to_owned()
        } else if cur_pan < 0.0 {
            format!("L{}", (-cur_pan * 100.0).round() as i32)
        } else {
            format!("R{}", (cur_pan * 100.0).round() as i32)
        };

        let pro_section = pro.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .pt(px(6.0))
                .border_t_1()
                .border_color(p.bg_subtle)
                .child(
                    div()
                        .flex()
                        .gap(px(3.0))
                        .child(
                            toggle_pill(eid("ch-mono", ch), "Mono", ch.mono, p.accent, &p)
                                .flex_1()
                                .h(px(20.0))
                                .px(px(4.0))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.toggle_channel_mono(id, cx)
                                })),
                        )
                        .child(
                            toggle_pill(eid("ch-solo", ch), "Solo", ch.solo, p.warn, &p)
                                .flex_1()
                                .h(px(20.0))
                                .px(px(4.0))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.toggle_channel_solo(id, cx)
                                })),
                        )
                        .child(
                            toggle_pill(eid("ch-phase", ch), "Ø", ch.phase_invert, p.danger, &p)
                                .h(px(20.0))
                                .px(px(6.0))
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.toggle_channel_phase(id, cx)
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(3.0))
                        .text_size(px(9.5))
                        .font_family(MONO_FONT_FAMILY)
                        .font_features(tabular_nums())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(1.0))
                                .rounded(px(4.0))
                                .bg(p.bg_inset)
                                .px(px(2.0))
                                .h(px(19.0))
                                .child(
                                    div()
                                        .id(eid("ch-trim-dn", ch))
                                        .px(px(2.0))
                                        .cursor_pointer()
                                        .text_color(p.text_muted)
                                        .hover(|s| s.text_color(p.text_primary))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_input_trim(id, cur_trim - 2.0, cx)
                                        }))
                                        .child("-"),
                                )
                                .child(
                                    div()
                                        .id(eid("ch-trim-val", ch))
                                        .cursor_pointer()
                                        .text_color(if cur_trim.abs() > 0.05 {
                                            p.text_accent
                                        } else {
                                            p.text_secondary
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_input_trim(id, 0.0, cx)
                                        }))
                                        .child(format!("{cur_trim:+.0}")),
                                )
                                .child(
                                    div()
                                        .id(eid("ch-trim-up", ch))
                                        .px(px(2.0))
                                        .cursor_pointer()
                                        .text_color(p.text_muted)
                                        .hover(|s| s.text_color(p.text_primary))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_input_trim(id, cur_trim + 2.0, cx)
                                        }))
                                        .child("+"),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(1.0))
                                .rounded(px(4.0))
                                .bg(p.bg_inset)
                                .px(px(2.0))
                                .h(px(19.0))
                                .child(
                                    div()
                                        .id(eid("ch-pan-l", ch))
                                        .px(px(2.0))
                                        .cursor_pointer()
                                        .text_color(p.text_muted)
                                        .hover(|s| s.text_color(p.text_primary))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_pan(id, cur_pan - 0.2, cx)
                                        }))
                                        .child("‹"),
                                )
                                .child(
                                    div()
                                        .id(eid("ch-pan-val", ch))
                                        .cursor_pointer()
                                        .text_color(if cur_pan.abs() > 0.04 {
                                            p.text_accent
                                        } else {
                                            p.text_secondary
                                        })
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_pan(id, 0.0, cx)
                                        }))
                                        .child(pan_label),
                                )
                                .child(
                                    div()
                                        .id(eid("ch-pan-r", ch))
                                        .px(px(2.0))
                                        .cursor_pointer()
                                        .text_color(p.text_muted)
                                        .hover(|s| s.text_color(p.text_primary))
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.set_channel_pan(id, cur_pan + 0.2, cx)
                                        }))
                                        .child("›"),
                                ),
                        )
                        .child(self.meter_cache.live_peak_badge(
                            id,
                            PeakBadgeVariant::VerticalCard,
                            cx,
                        )),
                )
        });

        let footer = self.render_strip_footer(ch, pro, &p, cx);
        let drag_palette = p;
        let accent = p.accent;
        let hover_bg = p.bg_hover;

        div()
            .id(eid("ch-card", ch))
            .flex_none()
            .w(px(card_width))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(7.0))
            .p(px(10.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if selected {
                p.accent
            } else if all_muted {
                p.muted_border
            } else {
                p.border_default
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _, cx| view.select_channel(id, cx)),
            )
            .on_drag(
                DragChannel {
                    id,
                    name: drag_name,
                },
                move |drag, _, _, cx| drag_badge_view(drag.name.clone(), &drag_palette, cx),
            )
            .drag_over::<DragChannel>(move |style, dragged, _, _| {
                if dragged.id != id {
                    style.border_2().border_color(accent).bg(hover_bg)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |view, dragged: &DragChannel, _, cx| {
                view.reorder_channel_to(dragged.id, id, cx);
            }))
            .child(header)
            .child(source_row)
            .child(route_grid)
            .child(fader_well)
            .child(level_bar)
            .children(pro_section)
            .child(footer)
    }

    /// Sleek single-row Horizontal Console strip (~62px tall): identity + illuminated mix chips +
    /// 1 horizontal hardware fader & live stereo VU meter + Mute All, Trims popover, Pro tools, FX.
    pub(crate) fn render_horizontal_channel_card(
        &self,
        ch: &ChannelState,
        visible_mixes: &[MixColumnId],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette();
        let pro = self.is_pro();
        let id = ch.id;
        let selected = self.selected_channel == Some(id);
        let has_routes = ch.has_any_routed_mix(visible_mixes);
        let all_muted = ch.all_routed_muted(visible_mixes);
        let master_gain = ch.master_fader_gain_db(visible_mixes);
        let ch_accent = parse_hex_color(&ch.color_accent, p.accent);
        let fader_fill = if !has_routes {
            alpha(p.text_muted, 0.35)
        } else if all_muted {
            alpha(p.danger, 0.55)
        } else {
            ch_accent
        };
        let notch_color = if !has_routes {
            p.text_muted
        } else if all_muted {
            p.danger
        } else {
            ch_accent
        };

        let renaming = self.focused_field == Some(TextFieldId::ChannelRename(id))
            && !matches!(self.popover, Some((PopoverKind::ChannelMenu(_), _)));
        let ch_name = ch.name.clone();
        let drag_name = ch_name.clone();

        let name_slot: gpui::AnyElement = if renaming {
            div()
                .w(px(148.0))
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
            let dbl_name = ch_name.clone();
            div()
                .id(eid("hch-name", ch))
                .truncate()
                .text_size(px(TEXT_BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.text_primary)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, ev: &MouseDownEvent, window, cx| {
                        if ev.click_count >= 2 {
                            cx.stop_propagation();
                            window.focus(&view.focus_handle, cx);
                            view.start_channel_rename(id, &dbl_name, cx);
                        }
                    }),
                )
                .child(ch_name)
                .into_any_element()
        };

        let cur_mode = ch.input_mode;
        let source_label = source_display_name(&ch.source, &self.devices);
        let is_app_bound = matches!(ch.source, AudioSource::Application { .. });
        let isolated = is_isolated_app(ch);
        let hw_mode_badge = (pro && is_hardware_input_channel(ch)).then(|| {
            toggle_pill(
                eid("hch-inmode", ch),
                input_mode_label(cur_mode),
                cur_mode == InputChannelMode::MonoLeft,
                p.accent,
                &p,
            )
            .h(px(18.0))
            .px(px(5.0))
            .flex_none()
            .whitespace_nowrap()
            .on_click(cx.listener(move |view, _, _, cx| {
                view.set_channel_input_mode(id, next_input_mode(cur_mode), cx);
            }))
        });

        let identity_col = div()
            .w(px(222.0))
            .flex_none()
            .overflow_hidden()
            .flex()
            .items_center()
            .gap(px(7.0))
            .cursor_grab()
            .child(
                div()
                    .flex_none()
                    .opacity(0.4)
                    .child(icon(GRIP_VERTICAL, 11.0, p.text_muted)),
            )
            .child(channel_avatar(ch, 36.0, &p))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(name_slot),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(Self::popover_opener(
                                div()
                                    .id(eid("hch-source", ch))
                                    .flex_1()
                                    .min_w(px(56.0))
                                    .h(px(19.0))
                                    .px(px(5.0))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .rounded(px(5.0))
                                    .bg(p.bg_inset)
                                    .border_1()
                                    .border_color(if is_app_bound {
                                        alpha(p.success, 0.28)
                                    } else {
                                        p.border_subtle
                                    })
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.bg_hover))
                                    .when(is_app_bound, |d| {
                                        d.child(
                                            div()
                                                .size(px(4.5))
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
                                            .whitespace_nowrap()
                                            .text_size(px(10.0))
                                            .text_color(p.text_secondary)
                                            .child(source_label),
                                    )
                                    .when(isolated, |d| {
                                        d.child(icon(SHIELD_CHECK, 10.0, p.success))
                                    })
                                    .child(icon(CHEVRON_DOWN, 9.5, p.text_muted)),
                                PopoverKind::ChannelSource(id),
                                cx,
                            ))
                            .children(hw_mode_badge),
                    ),
            );

        // Illuminated mix route pills (compact fixed-width chips for clean vertical alignment).
        let chip_cols = visible_mixes.len().clamp(1, 3);
        let route_col_w = (chip_cols as f32) * 70.0 + (chip_cols.saturating_sub(1) as f32) * 4.0;
        let mut route_chips = div()
            .flex_none()
            .w(px(route_col_w))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(4.0));
        for &col in visible_mixes {
            route_chips = route_chips.child(
                self.render_mix_route_chip("hch-rt", ch, col, &p, cx)
                    .w(px(70.0)),
            );
        }

        // Single horizontal hardware fader + readout + sleek live stereo VU meter below.
        let readout = if !has_routes {
            "—".to_owned()
        } else if pro {
            format_db(master_gain)
        } else {
            format_percent(master_gain)
        };

        let live_h_meter = self.meter_cache.live_meter(
            MeterKey::ChannelHorizontal(id),
            MeterSource::Channel(id),
            false,
            cx,
        );

        let fader_col = div()
            .flex_1()
            .min_w(px(176.0))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w(px(110.0)).child(console_fader(
                        eid("hch-master-fdr", ch),
                        false,
                        gain_db_to_ratio(master_gain),
                        gain_db_to_ratio(0.0),
                        fader_fill,
                        notch_color,
                        &p,
                        cx,
                        move |view, input, cx| view.channel_master_slider_input(id, input, cx),
                    )))
                    .child(
                        div()
                            .id(eid("hch-master-val", ch))
                            .w(px(50.0))
                            .flex_none()
                            .whitespace_nowrap()
                            .text_right()
                            .text_size(px(TEXT_CAPTION))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if !has_routes || all_muted {
                                p.text_muted
                            } else {
                                p.text_primary
                            })
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.select_channel(id, cx);
                                view.reset_channel_volumes(id, cx);
                            }))
                            .child(readout),
                    ),
            )
            .child(live_h_meter);

        // Right controls: Mute All, Per-Mix Trims, optional VM aux, optional Pro pills, FX, Menu.
        let mute_all_btn = div()
            .id(eid("hch-mute-all", ch))
            .flex_none()
            .size(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(RADIUS_CONTROL))
            .bg(if all_muted {
                p.muted_surface
            } else {
                p.bg_elevated
            })
            .border_1()
            .border_color(if all_muted {
                p.muted_border
            } else {
                p.border_subtle
            })
            .when(!has_routes, |d| d.opacity(0.45))
            .cursor_pointer()
            .hover(|s| {
                s.bg(if all_muted {
                    alpha(p.danger, 0.24)
                } else {
                    p.bg_hover
                })
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |view, _, _, cx| {
                if view.channel(id).is_some_and(|c| {
                    c.has_any_routed_mix(&view.state.ordered_visible_mix_columns())
                }) {
                    view.toggle_channel_mute_all(id, cx);
                }
            }))
            .child(icon(
                if all_muted { VOLUME_MUTED } else { VOLUME },
                14.5,
                if all_muted {
                    p.danger
                } else {
                    p.text_secondary
                },
            ));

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
            .gap(px(5.0))
            .child(mute_all_btn)
            .child(self.render_trims_trigger(eid("hch-trims", ch), ch, visible_mixes, 28.0, &p, cx))
            .when(pro, |d| {
                d.child(
                    self.meter_cache
                        .live_peak_badge(id, PeakBadgeVariant::HorizontalCard, cx),
                )
                .child(
                    toggle_pill(eid("hch-phase", ch), "Ø", ch.phase_invert, p.danger, &p)
                        .px(px(6.0))
                        .on_click(
                            cx.listener(move |view, _, _, cx| view.toggle_channel_phase(id, cx)),
                        ),
                )
                .child(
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
            .child(Self::popover_opener(
                div()
                    .id(eid("hch-fx", ch))
                    .min_w(px(64.0))
                    .flex_none()
                    .h(px(28.0))
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .whitespace_nowrap()
                    .rounded(px(RADIUS_PILL))
                    .bg(if fx_on {
                        alpha(p.accent, 0.14)
                    } else {
                        p.bg_elevated
                    })
                    .border_1()
                    .border_color(if fx_on {
                        alpha(p.accent, 0.40)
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
                    .child(icon(
                        SPARKLES,
                        14.0,
                        if fx_on { p.accent } else { p.text_secondary },
                    ))
                    .child(fx_label)
                    .when(fx_on, |d| {
                        d.child(div().size(px(5.0)).rounded(px(RADIUS_PILL)).bg(p.accent))
                    }),
                PopoverKind::ChannelEffects(id),
                cx,
            ))
            .child(Self::popover_opener(
                icon_button_raw(eid("hch-more", ch), MORE, p.text_secondary, &p).size(px(26.0)),
                PopoverKind::ChannelMenu(id),
                cx,
            ));

        let drag_palette = p;
        let accent = p.accent;
        let hover_bg = p.bg_hover;

        div()
            .id(eid("hch-card", ch))
            .flex_none()
            .w_full()
            .px(px(12.0))
            .py(px(9.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if selected {
                p.accent
            } else if all_muted {
                p.muted_border
            } else {
                p.border_default
            })
            .flex()
            .items_center()
            .gap(px(12.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _, cx| view.select_channel(id, cx)),
            )
            .on_drag(
                DragChannel {
                    id,
                    name: drag_name,
                },
                move |drag, _, _, cx| drag_badge_view(drag.name.clone(), &drag_palette, cx),
            )
            .drag_over::<DragChannel>(move |style, dragged, _, _| {
                if dragged.id != id {
                    style.border_2().border_color(accent).bg(hover_bg)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(move |view, dragged: &DragChannel, _, cx| {
                view.reorder_channel_to(dragged.id, id, cx);
            }))
            .child(identity_col)
            .child(route_chips)
            .child(fader_col)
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
            .gap(px(5.0))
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
                    .size(px(26.0))
                    .on_click(cx.listener(move |view, _, _, cx| view.toggle_channel_link(id, cx))),
                )
            })
            .child(Self::popover_opener(
                div()
                    .id(eid("ch-fx", ch))
                    .flex_1()
                    .h(px(26.0))
                    .flex()
                    .items_center()
                    .justify_center()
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
                    .child(icon(
                        SPARKLES,
                        14.0,
                        if fx_on { p.accent } else { p.text_secondary },
                    ))
                    .child(fx_label)
                    .when(fx_on, |d| {
                        d.child(div().size(px(5.0)).rounded(px(RADIUS_PILL)).bg(p.accent))
                    }),
                PopoverKind::ChannelEffects(id),
                cx,
            ))
    }
}
