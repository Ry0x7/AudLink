//! Floating Sound FX & Voicemeeter Banana 2D Intellipan sheet (`Easy FX` | `Advanced DSP`).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    canvas, div, ease_out_quint, prelude::*, px, relative, Animation, AnimationExt, Bounds,
    Context, Div, ElementId, FontWeight, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels,
};

use crate::domain::models::{
    AudioEnhancerPreset, ChannelState, IntellipanMode, SpatialMode, SpatialPreset, VoicePreset,
    MAX_COMP_MAKEUP_DB, MAX_COMP_RATIO, MAX_COMP_THRESHOLD_DB, MAX_EQ_FREQ_HZ, MAX_EQ_GAIN_DB,
    MAX_GATE_THRESHOLD_DB, MAX_LIMITER_CEILING_DB, MIN_COMP_MAKEUP_DB, MIN_COMP_RATIO,
    MIN_COMP_THRESHOLD_DB, MIN_EQ_FREQ_HZ, MIN_EQ_GAIN_DB, MIN_GATE_THRESHOLD_DB,
    MIN_LIMITER_CEILING_DB,
};
use crate::ui::components::app_avatar::channel_avatar;
use crate::ui::components::controls::{
    button, icon_button, segmented, slider, switch, toggle_pill, SliderInput, ViewAction,
};
use crate::ui::design::icons::WIN_CLOSE;
use crate::ui::design::theme::{alpha, modal_shadows, opaque, specular_top_rim, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION, TEXT_CONTROL, TEXT_SECTION,
};
use crate::ui::model::{
    format_db, format_hz, format_ratio, hz_to_ratio, pad_point_to_xy, range_to_ratio, ratio_to_hz,
    ratio_to_range, VOICE_PRESETS,
};
use crate::ui::pages::effects::{
    is_hardware_input_channel, render_input_mode_selector, spatial_preset_label,
};
use crate::ui::state::{clamp_scroll_y, MixerView};

const HPF_MIN_HZ: f32 = 20.0;
const HPF_MAX_HZ: f32 = 500.0;
const PAD_SIZE_PX: f32 = 180.0;
const BAND_NAMES: [&str; 4] = ["Low Shelf", "Low Mid", "High Mid", "High Shelf"];
const BAND_DEFAULT_HZ: [f32; 4] = [100.0, 400.0, 2_500.0, 8_000.0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FxTab {
    Easy,
    Advanced,
}

fn section_card(p: &Palette) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .p(px(12.0))
        .rounded(px(RADIUS_CARD))
        .bg(p.bg_elevated)
        .border_1()
        .border_color(p.border_subtle)
}

pub(crate) fn next_linear(
    input: SliderInput,
    cur: f32,
    min: f32,
    max: f32,
    step: f32,
    reset: f32,
) -> f32 {
    match input {
        SliderInput::Set(r) => ratio_to_range(r, min, max, step),
        SliderInput::Step(d) => (cur + d * step).clamp(min, max),
        SliderInput::Reset => reset,
    }
}

pub(crate) fn next_hz(input: SliderInput, cur: f32, min: f32, max: f32, reset: f32) -> f32 {
    match input {
        SliderInput::Set(r) => ratio_to_hz(r, min, max),
        SliderInput::Step(d) => {
            let r = (hz_to_ratio(cur, min, max) + d * 0.03).clamp(0.0, 1.0);
            ratio_to_hz(r, min, max)
        }
        SliderInput::Reset => reset,
    }
}

impl MixerView {
    pub(crate) fn render_fx_sheet(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (id, tab) = self.fx_sheet?;
        let ch = self.channel(id)?.clone();
        let p = self.palette();
        let fx_on = !ch.dsp_chain.dsp_bypass;

        let easy_tab: ViewAction = Rc::new(move |v, cx| {
            v.fx_sheet = Some((id, FxTab::Easy));
            v.reset_fx_sheet_scroll();
            cx.notify();
        });
        let adv_tab: ViewAction = Rc::new(move |v, cx| {
            v.fx_sheet = Some((id, FxTab::Advanced));
            v.reset_fx_sheet_scroll();
            cx.notify();
        });

        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.0))
            .pb(px(12.0))
            .border_b_1()
            .border_color(p.border_subtle)
            .child(channel_avatar(&ch, 32.0, &p))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(TEXT_SECTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{} — Sound FX", ch.name)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .text_color(if fx_on {
                                p.text_secondary
                            } else {
                                p.text_muted
                            })
                            .child(if fx_on { "FX On" } else { "FX Off" }),
                    )
                    .child(switch(
                        "fx-master-sw",
                        fx_on,
                        p.accent,
                        &p,
                        cx,
                        move |v, cx| v.toggle_fx_bypass(id, cx),
                    )),
            )
            .child(segmented(
                "fx-tab",
                vec![
                    ("Easy FX".into(), tab == FxTab::Easy, easy_tab),
                    ("Advanced DSP".into(), tab == FxTab::Advanced, adv_tab),
                ],
                &p,
                cx,
            ))
            .child(
                icon_button("fx-close", WIN_CLOSE, p.text_secondary, &p).on_click(cx.listener(
                    |view, _, _, cx| {
                        view.fx_sheet = None;
                        cx.notify();
                    },
                )),
            );

        let body = match tab {
            FxTab::Easy => self.render_easy_fx(&ch, &p, cx).into_any_element(),
            FxTab::Advanced => self.render_advanced_dsp(&ch, &p, cx).into_any_element(),
        };

        let dark = self.is_dark();

        Some(
            div()
                .id("fx-layer")
                .absolute()
                .inset_0()
                .child(
                    div()
                        .id("fx-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(p.scrim)
                        .occlude()
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|view, _, _, cx| {
                                view.fx_sheet = None;
                                cx.notify();
                            }),
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .id("fx-sheet-card")
                                .w(px(640.0))
                                .max_h(px(620.0))
                                .overflow_hidden()
                                .rounded(px(14.0))
                                .bg(opaque(p.bg_surface))
                                .border_1()
                                .border_color(p.border_subtle)
                                .shadow(modal_shadows(dark))
                                .flex()
                                .flex_col()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .flex_none()
                                        .h(px(1.0))
                                        .w_full()
                                        .bg(specular_top_rim(dark)),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .p(px(18.0))
                                        .flex()
                                        .flex_col()
                                        .gap(px(14.0))
                                        .child(header)
                                        .child(
                                            div()
                                                .id("fx-sheet-body")
                                                .w_full()
                                                .max_h(px(510.0))
                                                .overflow_y_scroll()
                                                .track_scroll(&self.fx_sheet_scroll)
                                                .on_scroll(cx.listener(|view, _, _, cx| {
                                                    clamp_scroll_y(&view.fx_sheet_scroll);
                                                    cx.stop_propagation();
                                                }))
                                                .pr(px(4.0))
                                                .when(!fx_on, |d| d.opacity(0.55))
                                                .child(body),
                                        ),
                                )
                                .with_animation(
                                    ElementId::Name(
                                        format!("fx-sheet-anim-{}", self.sheet_nonce).into(),
                                    ),
                                    Animation::new(Duration::from_millis(180))
                                        .with_easing(ease_out_quint()),
                                    |el, delta| el.opacity(0.25 + 0.75 * delta),
                                ),
                        ),
                ),
        )
    }

    fn render_easy_fx(&self, ch: &ChannelState, p: &Palette, cx: &mut Context<Self>) -> Div {
        let id = ch.id;
        let dsp_engaged = ch.dsp_chain.eq.enabled
            || ch.dsp_chain.compressor.enabled
            || ch.dsp_chain.noise_gate.enabled
            || ch.dsp_chain.auto_gain.enabled
            || ch.dsp_chain.voice_enhancer.enabled
            || ch.dsp_chain.audio_enhancer.enabled;

        // 7 one-click presets
        let mut preset_row = div().flex().flex_wrap().gap(px(8.0));
        for (preset, label) in VOICE_PRESETS {
            let active = dsp_engaged && ch.simple_fx.preset == preset;
            preset_row = preset_row.child(
                toggle_pill(
                    ElementId::Name(format!("fx-preset-{preset:?}").into()),
                    label,
                    active,
                    p.accent,
                    p,
                )
                .h(px(30.0))
                .px(px(12.0))
                .text_size(px(TEXT_CONTROL))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.apply_voice_preset(id, preset, cx);
                })),
            );
        }

        let presets_card = section_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Voice Presets"),
                    )
                    .when(
                        dsp_engaged && ch.simple_fx.preset == VoicePreset::Custom,
                        |d| {
                            d.child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child("Custom"),
                            )
                        },
                    ),
            )
            .child(preset_row);

        // Left column: 2D Intellipan pad
        let pad_card = self.render_intellipan_card(ch, p, cx);

        // Right column: Voice Smoothness, Noise Reduction, Mono Mix
        let comp = ch.simple_fx.comp_amount;
        let gate = ch.simple_fx.gate_amount;
        let comp_pct = (comp * 100.0).round() as u8;
        let gate_pct = (gate * 100.0).round() as u8;

        let controls_col = div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                section_card(p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Voice Smoothness"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_secondary)
                                    .child(format!("{comp_pct}%")),
                            ),
                    )
                    .child(slider(
                        "fx-easy-comp",
                        false,
                        comp,
                        p.accent,
                        p,
                        cx,
                        move |v, input, cx| {
                            let cur_gate = v
                                .channel(id)
                                .map(|c| c.simple_fx.gate_amount)
                                .unwrap_or(gate);
                            let cur_comp = v
                                .channel(id)
                                .map(|c| c.simple_fx.comp_amount)
                                .unwrap_or(comp);
                            let next = match input {
                                SliderInput::Set(r) => (r * 100.0).round() / 100.0,
                                SliderInput::Step(d) => (cur_comp + d * 0.05).clamp(0.0, 1.0),
                                SliderInput::Reset => 0.0,
                            };
                            v.set_simple_macros(id, next, cur_gate, cx);
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("Evens out loud peaks and quiet words"),
                    ),
            )
            .child(
                section_card(p)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Noise Reduction"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(self.meter_cache.live_gate_badge(id, cx))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_CONTROL))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text_secondary)
                                            .child(format!("{gate_pct}%")),
                                    ),
                            ),
                    )
                    .child(slider(
                        "fx-easy-gate",
                        false,
                        gate,
                        p.success,
                        p,
                        cx,
                        move |v, input, cx| {
                            let cur_comp = v
                                .channel(id)
                                .map(|c| c.simple_fx.comp_amount)
                                .unwrap_or(comp);
                            let cur_gate = v
                                .channel(id)
                                .map(|c| c.simple_fx.gate_amount)
                                .unwrap_or(gate);
                            let next = match input {
                                SliderInput::Set(r) => (r * 100.0).round() / 100.0,
                                SliderInput::Step(d) => (cur_gate + d * 0.05).clamp(0.0, 1.0),
                                SliderInput::Reset => 0.0,
                            };
                            v.set_simple_macros(id, cur_comp, next, cx);
                        },
                    ))
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("Cuts keyboard clicks & room hum between sentences"),
                    ),
            )
            .child(
                section_card(p).child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(TEXT_CONTROL))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Mono Mix"),
                                )
                                .child(
                                    div()
                                        .text_size(px(TEXT_CAPTION))
                                        .text_color(p.text_muted)
                                        .child("Center left & right channels"),
                                ),
                        )
                        .child(switch(
                            "fx-easy-mono",
                            ch.mono,
                            p.accent,
                            p,
                            cx,
                            move |v, cx| v.toggle_channel_mono(id, cx),
                        )),
                ),
            )
            .child({
                let af = ch.dsp_chain.anti_feedback;
                section_card(p).child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_size(px(TEXT_CONTROL))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Speaker Anti-Feedback"),
                                )
                                .child(
                                    div()
                                        .text_size(px(TEXT_CAPTION))
                                        .text_color(p.text_muted)
                                        .child("Karaoke howl killer, echo cancel & low-lag mic"),
                                ),
                        )
                        .child(switch(
                            "fx-easy-af",
                            af.enabled,
                            p.success,
                            p,
                            cx,
                            move |v, cx| {
                                v.mutate_channel_dsp(
                                    id,
                                    |d| {
                                        d.anti_feedback.enabled = !d.anti_feedback.enabled;
                                        if d.anti_feedback.enabled {
                                            d.dsp_bypass = false;
                                        }
                                    },
                                    cx,
                                );
                            },
                        )),
                )
            });

        let input_mode_card = is_hardware_input_channel(ch)
            .then(|| section_card(p).child(render_input_mode_selector(ch, "fx-in-mode", p, cx)));

        // 1-click Spatial & 8D Audio quick presets
        let sp = ch.dsp_chain.spatial;
        let mut spatial_row = div().flex().flex_wrap().gap(px(6.0));
        for preset in SpatialPreset::ALL {
            let active = sp == preset.to_spatial_config();
            spatial_row = spatial_row.child(
                toggle_pill(
                    ElementId::Name(format!("fx-sp-{preset:?}").into()),
                    spatial_preset_label(preset),
                    active,
                    if matches!(
                        preset,
                        SpatialPreset::Orbit8DSlow | SpatialPreset::Orbit8DClub
                    ) {
                        p.success
                    } else {
                        p.accent
                    },
                    p,
                )
                .h(px(26.0))
                .px(px(10.0))
                .text_size(px(TEXT_CAPTION))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.apply_channel_spatial_preset(id, preset, cx);
                })),
            );
        }
        let spatial_badge = match sp.mode {
            SpatialMode::Off => "Off",
            SpatialMode::Spatial3D => "Spatial 3D",
            SpatialMode::Orbit8D => "8D Orbit",
        };
        let spatial_card = section_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Spatial & 8D Audio"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(if sp.mode == SpatialMode::Off {
                                p.text_muted
                            } else {
                                p.accent
                            })
                            .child(spatial_badge),
                    ),
            )
            .child(spatial_row);

        let quick_enhance_card = if is_hardware_input_channel(ch) {
            let agc_on = ch.dsp_chain.auto_gain.enabled;
            let ve_on = ch.dsp_chain.voice_enhancer.enabled;
            section_card(p)
                .child(
                    div()
                        .text_size(px(TEXT_CONTROL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Mic Enhancement"),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(8.0))
                        .child(
                            toggle_pill("fx-easy-agc", "Auto-Gain (AGC)", agc_on, p.accent, p)
                                .h(px(28.0))
                                .px(px(11.0))
                                .text_size(px(TEXT_CAPTION))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.mutate_channel_dsp(
                                        id,
                                        |d| d.auto_gain.enabled = !d.auto_gain.enabled,
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            toggle_pill("fx-easy-ve", "Voice Enhancer", ve_on, p.success, p)
                                .h(px(28.0))
                                .px(px(11.0))
                                .text_size(px(TEXT_CAPTION))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.mutate_channel_dsp(
                                        id,
                                        |d| d.voice_enhancer.enabled = !d.voice_enhancer.enabled,
                                        cx,
                                    );
                                })),
                        ),
                )
        } else {
            let ae = ch.dsp_chain.audio_enhancer;
            let duck_on = ch.dsp_chain.sidechain_duck.enabled;
            let mut ae_row = div().flex().flex_wrap().gap(px(6.0));
            for preset in AudioEnhancerPreset::ALL {
                let active =
                    ae.enabled && ae.preset == preset && preset != AudioEnhancerPreset::Off;
                ae_row = ae_row.child(
                    toggle_pill(
                        ElementId::Name(format!("fx-ae-{preset:?}").into()),
                        preset.label(),
                        active,
                        p.accent,
                        p,
                    )
                    .h(px(26.0))
                    .px(px(10.0))
                    .text_size(px(TEXT_CAPTION))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        v.mutate_channel_dsp(id, |d| d.audio_enhancer = preset.to_config(), cx);
                    })),
                );
            }
            section_card(p)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(TEXT_CONTROL))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Audio Enhancer & Auto-Duck"),
                        )
                        .child(
                            toggle_pill("fx-easy-duck", "Mic Auto-Duck", duck_on, p.warn, p)
                                .h(px(24.0))
                                .px(px(10.0))
                                .text_size(px(TEXT_CAPTION))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.mutate_channel_dsp(
                                        id,
                                        |d| d.sidechain_duck.enabled = !d.sidechain_duck.enabled,
                                        cx,
                                    );
                                })),
                        ),
                )
                .child(ae_row)
        };

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .children(input_mode_card)
            .child(presets_card)
            .child(quick_enhance_card)
            .child(spatial_card)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_stretch()
                    .gap(px(12.0))
                    .child(pad_card)
                    .child(controls_col),
            )
    }

    pub(crate) fn render_intellipan_card(
        &self,
        ch: &ChannelState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = ch.id;
        let ip = ch.intellipan;
        let is_color = ip.mode == IntellipanMode::ColorPanel;
        let color_active = ip.enabled && (ip.color_x.abs() > 0.01 || ip.color_y.abs() > 0.01);
        let pan_active = ip.enabled && (ip.pan_x.abs() > 0.01 || ip.pan_y.abs() > 0.01);
        let pad_accent = if is_color { p.accent } else { p.success };

        let (left_lbl, right_lbl, top_lbl, bottom_lbl) = if is_color {
            ("Warm", "Bright", "Presence", "Smooth")
        } else {
            ("Left", "Right", "Wide", "Narrow")
        };

        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let (b_down, b_move, b_paint) = (bounds.clone(), bounds.clone(), bounds.clone());
        let (ax, ay) = ip.active_xy();
        let px_ratio = ((ax + 1.0) * 0.5).clamp(0.0, 1.0);
        let py_ratio = ((1.0 - ay) * 0.5).clamp(0.0, 1.0);

        let ip_tab = |tab_id: &'static str,
                      label: &'static str,
                      selected: bool,
                      has_dot: bool,
                      dot_color: gpui::Hsla| {
            div()
                .id(tab_id)
                .flex_1()
                .h(px(24.0))
                .px(px(8.0))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .rounded(px(RADIUS_CONTROL - 1.0))
                .border_1()
                .text_size(px(TEXT_CAPTION))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if selected {
                    p.text_primary
                } else {
                    p.text_secondary
                })
                .when(selected, |d| {
                    d.bg(p.bg_elevated).border_color(p.border_default)
                })
                .when(!selected, |d| {
                    d.border_color(gpui::transparent_black())
                        .hover(|s| s.text_color(p.text_primary))
                })
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(label)
                .when(has_dot, |d| {
                    d.child(
                        div()
                            .size(px(5.5))
                            .flex_none()
                            .rounded(px(RADIUS_PILL))
                            .bg(dot_color),
                    )
                })
        };

        let mode_tabs = div()
            .flex()
            .flex_row()
            .p(px(2.0))
            .gap(px(2.0))
            .rounded(px(RADIUS_CONTROL + 1.0))
            .bg(p.bg_inset)
            .border_1()
            .border_color(p.bg_subtle)
            .child(
                ip_tab(
                    "fx-ip-tab-color",
                    "Tone Color",
                    is_color,
                    color_active,
                    p.accent,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    let mut next = v.channel(id).map(|c| c.intellipan).unwrap_or(ip);
                    next.mode = IntellipanMode::ColorPanel;
                    next.sync_active_xy();
                    v.set_intellipan(id, next, cx);
                })),
            )
            .child(
                ip_tab(
                    "fx-ip-tab-pan",
                    "Stereo Pan",
                    !is_color,
                    pan_active,
                    p.success,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    let mut next = v.channel(id).map(|c| c.intellipan).unwrap_or(ip);
                    next.mode = IntellipanMode::StereoPan;
                    next.sync_active_xy();
                    v.set_intellipan(id, next, cx);
                })),
            );

        let pad = div()
            .id("intellipan-pad")
            .relative()
            .size(px(PAD_SIZE_PX))
            .rounded(px(10.0))
            .bg(p.bg_inset)
            .border_1()
            .border_color(if ip.enabled {
                alpha(pad_accent, 0.45)
            } else {
                p.border_subtle
            })
            .cursor_pointer()
            // Subtle hairline crosshairs
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(0.5))
                    .w(px(1.0))
                    .bg(p.border_subtle),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(relative(0.5))
                    .h(px(1.0))
                    .bg(p.border_subtle),
            )
            // Axis captions
            .child(
                div()
                    .absolute()
                    .top(px(6.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .text_size(px(10.0))
                    .text_color(p.text_muted)
                    .child(top_lbl),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(6.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .text_size(px(10.0))
                    .text_color(p.text_muted)
                    .child(bottom_lbl),
            )
            .child(
                div()
                    .absolute()
                    .left(px(6.0))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .text_size(px(10.0))
                    .text_color(p.text_muted)
                    .child(left_lbl),
            )
            .child(
                div()
                    .absolute()
                    .right(px(6.0))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .text_size(px(10.0))
                    .text_color(p.text_muted)
                    .child(right_lbl),
            )
            // Interactive circular puck
            .child(
                div()
                    .absolute()
                    .left(relative(px_ratio))
                    .top(relative(py_ratio))
                    .size(px(0.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .size(px(18.0))
                            .flex_none()
                            .rounded(px(RADIUS_PILL))
                            .bg(if ip.enabled { pad_accent } else { p.text_muted })
                            .border_2()
                            .border_color(p.white)
                            .shadow_sm(),
                    ),
            )
            .child(
                canvas(move |b, _, _| b_paint.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, ev: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let mut cur = view.channel(id).map(|c| c.intellipan).unwrap_or(ip);
                    if ev.click_count >= 2 {
                        cur.set_active_xy(0.0, 0.0);
                        view.set_intellipan(id, cur, cx);
                    } else {
                        let b = b_down.get();
                        let (x, y) = pad_point_to_xy(
                            f32::from(ev.position.x - b.origin.x),
                            f32::from(ev.position.y - b.origin.y),
                            f32::from(b.size.width),
                            f32::from(b.size.height),
                        );
                        cur.enabled = true;
                        cur.set_active_xy(x, y);
                        view.set_intellipan(id, cur, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |view, ev: &MouseMoveEvent, _, cx| {
                if ev.dragging() {
                    let b = b_move.get();
                    let mut cur = view.channel(id).map(|c| c.intellipan).unwrap_or(ip);
                    let (x, y) = pad_point_to_xy(
                        f32::from(ev.position.x - b.origin.x),
                        f32::from(ev.position.y - b.origin.y),
                        f32::from(b.size.width),
                        f32::from(b.size.height),
                    );
                    cur.enabled = true;
                    cur.set_active_xy(x, y);
                    view.set_intellipan(id, cur, cx);
                }
            }));

        let readout_text = if is_color {
            format!("Color X {:+.2} · Y {:+.2}", ip.color_x, ip.color_y)
        } else {
            format!("Pan X {:+.2} · W {:+.2}", ip.pan_x, ip.pan_y)
        };
        let other_summary = if is_color && pan_active {
            Some(format!("Pan active ({:+.2}, {:+.2})", ip.pan_x, ip.pan_y))
        } else if !is_color && color_active {
            Some(format!(
                "Tone active ({:+.2}, {:+.2})",
                ip.color_x, ip.color_y
            ))
        } else {
            None
        };

        section_card(p)
            .flex_none()
            .w(px(244.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Tone & Pan Pad"),
                    )
                    .child(switch(
                        "fx-ip-en",
                        ip.enabled,
                        p.accent,
                        p,
                        cx,
                        move |v, cx| {
                            let mut next = v.channel(id).map(|c| c.intellipan).unwrap_or(ip);
                            next.enabled = !next.enabled;
                            v.set_intellipan(id, next, cx);
                        },
                    )),
            )
            .child(mode_tabs)
            .child(div().flex().justify_center().child(pad))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_family(MONO_FONT_FAMILY)
                                    .font_features(tabular_nums())
                                    .text_color(p.text_secondary)
                                    .child(readout_text),
                            )
                            .when_some(other_summary, |d, summary| {
                                d.child(
                                    div()
                                        .text_size(px(9.5))
                                        .font_family(MONO_FONT_FAMILY)
                                        .font_features(tabular_nums())
                                        .text_color(p.text_muted)
                                        .child(summary),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                button("fx-ip-reset-tab", None, "Reset Tab", p)
                                    .flex_1()
                                    .h(px(24.0))
                                    .px(px(6.0))
                                    .justify_center()
                                    .text_size(px(TEXT_CAPTION))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        let mut cur =
                                            v.channel(id).map(|c| c.intellipan).unwrap_or(ip);
                                        cur.set_active_xy(0.0, 0.0);
                                        v.set_intellipan(id, cur, cx);
                                    })),
                            )
                            .child(
                                button("fx-ip-reset-all", None, "Reset All", p)
                                    .flex_1()
                                    .h(px(24.0))
                                    .px(px(6.0))
                                    .justify_center()
                                    .text_size(px(TEXT_CAPTION))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        let mut cur =
                                            v.channel(id).map(|c| c.intellipan).unwrap_or(ip);
                                        cur.color_x = 0.0;
                                        cur.color_y = 0.0;
                                        cur.pan_x = 0.0;
                                        cur.pan_y = 0.0;
                                        cur.sync_active_xy();
                                        v.set_intellipan(id, cur, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_advanced_dsp(
        &self,
        ch: &ChannelState,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = ch.id;
        let dsp = ch.dsp_chain;

        // 1. High-Pass Filter
        let hpf = dsp.eq.high_pass;
        let hpf_card = section_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("High-Pass Filter"),
                    )
                    .child(switch(
                        "dsp-hpf-sw",
                        hpf.enabled,
                        p.accent,
                        p,
                        cx,
                        move |v, cx| {
                            v.mutate_channel_dsp(
                                id,
                                |d| d.eq.high_pass.enabled = !d.eq.high_pass.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "dsp-hpf-hz",
                "Cutoff",
                format_hz(hpf.freq_hz),
                hz_to_ratio(hpf.freq_hz, HPF_MIN_HZ, HPF_MAX_HZ),
                p.accent,
                p,
                cx,
                move |v, input, cx| {
                    v.mutate_channel_dsp(
                        id,
                        |d| {
                            d.eq.high_pass.freq_hz = next_hz(
                                input,
                                d.eq.high_pass.freq_hz,
                                HPF_MIN_HZ,
                                HPF_MAX_HZ,
                                80.0,
                            );
                        },
                        cx,
                    );
                },
            ));

        // 2. 4-Band Parametric EQ
        let mut bands_grid = div().flex().flex_col().gap(px(8.0));
        for row_idx in 0..2 {
            let mut row = div().flex().gap(px(8.0));
            for col_idx in 0..2 {
                let idx = row_idx * 2 + col_idx;
                let band = dsp.eq.bands[idx];
                let default_hz = BAND_DEFAULT_HZ[idx];
                row = row.child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .p(px(10.0))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(p.bg_inset)
                        .border_1()
                        .border_color(p.bg_subtle)
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(TEXT_CAPTION))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if band.enabled {
                                            p.text_primary
                                        } else {
                                            p.text_muted
                                        })
                                        .child(BAND_NAMES[idx]),
                                )
                                .child(
                                    toggle_pill(
                                        ElementId::Name(format!("dsp-eq-b-en-{idx}").into()),
                                        if band.enabled { "On" } else { "Off" },
                                        band.enabled,
                                        p.accent,
                                        p,
                                    )
                                    .h(px(18.0))
                                    .px(px(7.0))
                                    .text_size(px(10.0))
                                    .on_click(cx.listener(
                                        move |v, _, _, cx| {
                                            v.mutate_channel_dsp(
                                                id,
                                                |d| {
                                                    d.eq.bands[idx].enabled =
                                                        !d.eq.bands[idx].enabled
                                                },
                                                cx,
                                            );
                                        },
                                    )),
                                ),
                        )
                        .child(param_slider_row(
                            ElementId::Name(format!("dsp-eq-hz-{idx}").into()),
                            "Freq",
                            format_hz(band.freq_hz),
                            hz_to_ratio(band.freq_hz, MIN_EQ_FREQ_HZ, MAX_EQ_FREQ_HZ),
                            p.accent,
                            p,
                            cx,
                            move |v, input, cx| {
                                v.mutate_channel_dsp(
                                    id,
                                    |d| {
                                        d.eq.bands[idx].freq_hz = next_hz(
                                            input,
                                            d.eq.bands[idx].freq_hz,
                                            MIN_EQ_FREQ_HZ,
                                            MAX_EQ_FREQ_HZ,
                                            default_hz,
                                        );
                                    },
                                    cx,
                                );
                            },
                        ))
                        .child(param_slider_row(
                            ElementId::Name(format!("dsp-eq-db-{idx}").into()),
                            "Gain",
                            format_db(band.gain_db),
                            range_to_ratio(band.gain_db, MIN_EQ_GAIN_DB, MAX_EQ_GAIN_DB),
                            p.success,
                            p,
                            cx,
                            move |v, input, cx| {
                                v.mutate_channel_dsp(
                                    id,
                                    |d| {
                                        d.eq.bands[idx].gain_db = next_linear(
                                            input,
                                            d.eq.bands[idx].gain_db,
                                            MIN_EQ_GAIN_DB,
                                            MAX_EQ_GAIN_DB,
                                            0.5,
                                            0.0,
                                        );
                                    },
                                    cx,
                                );
                            },
                        )),
                );
            }
            bands_grid = bands_grid.child(row);
        }

        let eq_card = section_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("4-Band Parametric EQ"),
                    )
                    .child(switch(
                        "dsp-eq-sw",
                        dsp.eq.enabled,
                        p.accent,
                        p,
                        cx,
                        move |v, cx| {
                            v.mutate_channel_dsp(id, |d| d.eq.enabled = !d.eq.enabled, cx);
                        },
                    )),
            )
            .child(bands_grid);

        // 3. Noise Gate
        let gate = dsp.noise_gate;
        let gate_card = section_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Noise Gate"),
                            )
                            .child(self.meter_cache.live_gate_badge(id, cx)),
                    )
                    .child(switch(
                        "dsp-gate-sw",
                        gate.enabled,
                        p.success,
                        p,
                        cx,
                        move |v, cx| {
                            v.mutate_channel_dsp(
                                id,
                                |d| d.noise_gate.enabled = !d.noise_gate.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "dsp-gate-th",
                "Threshold",
                format_db(gate.threshold_db),
                range_to_ratio(
                    gate.threshold_db,
                    MIN_GATE_THRESHOLD_DB,
                    MAX_GATE_THRESHOLD_DB,
                ),
                p.success,
                p,
                cx,
                move |v, input, cx| {
                    v.mutate_channel_dsp(
                        id,
                        |d| {
                            d.noise_gate.threshold_db = next_linear(
                                input,
                                d.noise_gate.threshold_db,
                                MIN_GATE_THRESHOLD_DB,
                                MAX_GATE_THRESHOLD_DB,
                                1.0,
                                -45.0,
                            );
                        },
                        cx,
                    );
                },
            ));

        // 4. Compressor
        let comp = dsp.compressor;
        let comp_card = section_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Compressor"),
                    )
                    .child(switch(
                        "dsp-comp-sw",
                        comp.enabled,
                        p.accent,
                        p,
                        cx,
                        move |v, cx| {
                            v.mutate_channel_dsp(
                                id,
                                |d| d.compressor.enabled = !d.compressor.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "dsp-comp-th",
                "Threshold",
                format_db(comp.threshold_db),
                range_to_ratio(
                    comp.threshold_db,
                    MIN_COMP_THRESHOLD_DB,
                    MAX_COMP_THRESHOLD_DB,
                ),
                p.accent,
                p,
                cx,
                move |v, input, cx| {
                    v.mutate_channel_dsp(
                        id,
                        |d| {
                            d.compressor.threshold_db = next_linear(
                                input,
                                d.compressor.threshold_db,
                                MIN_COMP_THRESHOLD_DB,
                                MAX_COMP_THRESHOLD_DB,
                                1.0,
                                -18.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "dsp-comp-rat",
                "Ratio",
                format_ratio(comp.ratio),
                range_to_ratio(comp.ratio, MIN_COMP_RATIO, MAX_COMP_RATIO),
                p.accent,
                p,
                cx,
                move |v, input, cx| {
                    v.mutate_channel_dsp(
                        id,
                        |d| {
                            d.compressor.ratio = next_linear(
                                input,
                                d.compressor.ratio,
                                MIN_COMP_RATIO,
                                MAX_COMP_RATIO,
                                0.5,
                                3.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(param_slider_row(
                "dsp-comp-mk",
                "Makeup",
                format_db(comp.makeup_gain_db),
                range_to_ratio(comp.makeup_gain_db, MIN_COMP_MAKEUP_DB, MAX_COMP_MAKEUP_DB),
                p.accent,
                p,
                cx,
                move |v, input, cx| {
                    v.mutate_channel_dsp(
                        id,
                        |d| {
                            d.compressor.makeup_gain_db = next_linear(
                                input,
                                d.compressor.makeup_gain_db,
                                MIN_COMP_MAKEUP_DB,
                                MAX_COMP_MAKEUP_DB,
                                0.5,
                                0.0,
                            );
                        },
                        cx,
                    );
                },
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(64.0))
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("Reduction"),
                    )
                    .child(div().flex_1().child(self.meter_cache.live_gr_bar(id, cx))),
            );

        // 5. Brickwall Limiter
        let lim = dsp.limiter;
        let lim_card = section_card(p)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Brickwall Limiter"),
                    )
                    .child(switch(
                        "dsp-lim-sw",
                        lim.enabled,
                        p.warn,
                        p,
                        cx,
                        move |v, cx| {
                            v.mutate_channel_dsp(
                                id,
                                |d| d.limiter.enabled = !d.limiter.enabled,
                                cx,
                            );
                        },
                    )),
            )
            .child(param_slider_row(
                "dsp-lim-ceil",
                "Ceiling",
                format_db(lim.ceiling_db),
                range_to_ratio(
                    lim.ceiling_db,
                    MIN_LIMITER_CEILING_DB,
                    MAX_LIMITER_CEILING_DB,
                ),
                p.warn,
                p,
                cx,
                move |v, input, cx| {
                    v.mutate_channel_dsp(
                        id,
                        |d| {
                            d.limiter.ceiling_db = next_linear(
                                input,
                                d.limiter.ceiling_db,
                                MIN_LIMITER_CEILING_DB,
                                MAX_LIMITER_CEILING_DB,
                                0.5,
                                -1.0,
                            );
                        },
                        cx,
                    );
                },
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(hpf_card)
            .child(eq_card)
            .child(gate_card)
            .child(comp_card)
            .child(lim_card)
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn param_slider_row(
    id: impl Into<ElementId>,
    label: &'static str,
    value: String,
    ratio: f32,
    fill: gpui::Hsla,
    p: &Palette,
    cx: &mut Context<MixerView>,
    on_input: impl Fn(&mut MixerView, SliderInput, &mut Context<MixerView>) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .w(px(64.0))
                .flex_none()
                .text_size(px(TEXT_CAPTION))
                .text_color(p.text_secondary)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(60.0))
                .child(slider(id, false, ratio, fill, p, cx, on_input)),
        )
        .child(
            div()
                .w(px(58.0))
                .flex_none()
                .text_right()
                .text_size(px(TEXT_CAPTION))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary)
                .child(value),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fx_slider_helpers_clamp_step_and_reset() {
        assert_eq!(
            next_linear(SliderInput::Set(0.5), -10.0, -24.0, 24.0, 0.5, 0.0),
            0.0
        );
        assert_eq!(
            next_linear(SliderInput::Step(1.0), 23.5, -24.0, 24.0, 1.0, 0.0),
            24.0
        );
        assert_eq!(
            next_linear(SliderInput::Reset, 12.0, -24.0, 24.0, 0.5, 0.0),
            0.0
        );

        assert_eq!(
            next_hz(SliderInput::Set(0.0), 100.0, 20.0, 500.0, 80.0),
            20.0
        );
        assert_eq!(
            next_hz(SliderInput::Set(1.0), 100.0, 20.0, 500.0, 80.0),
            500.0
        );
        assert_eq!(next_hz(SliderInput::Reset, 240.0, 20.0, 500.0, 80.0), 80.0);
        let up = next_hz(SliderInput::Step(1.0), 80.0, 20.0, 500.0, 80.0);
        assert!(up > 80.0 && up <= 500.0);
    }
}
