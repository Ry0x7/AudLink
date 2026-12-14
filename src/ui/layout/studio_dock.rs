//! Potato Bottom Studio Dock: auto-shown on tall/maximized screens (`>= 880px`) with a
//! header collapse toggle. Combines a full-width live 32-band FFT Spectrum Analyzer
//! (`Bars` / `Curve` / `Mirror`, `Master` or `Selected` strip) + Selected Strip Quick FX
//! toggles, Quick Soundboard Pads, and a live Tape Recorder deck in one calm hairline tray.

use std::path::Path;
use std::rc::Rc;

use gpui::{div, prelude::*, px, Context, Div, ElementId, FontWeight, MouseButton};

use crate::domain::models::{RecordingSource, WavBitDepth};
use crate::system::settings::{SpectrumSource, SpectrumStyle};
use crate::ui::components::controls::{segmented_compact, ViewAction};
use crate::ui::design::icons::{icon, CHEVRON_RIGHT, RECORD_DOT, STOP_SQUARE};
use crate::ui::design::theme::{alpha, parse_hex_color, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{tabular_nums, MONO_FONT_FAMILY, TEXT_CAPTION};
use crate::ui::model::{format_duration_ms, NavPage};
use crate::ui::state::MixerView;

/// Fixed height of the unified Potato Bottom Studio Dock on tall monitors.
pub(crate) const POTATO_STUDIO_DOCK_HEIGHT_PX: f32 = 204.0;

/// Minimum viewport height before the Studio Dock auto-shows below the Potato console,
/// keeping `1280x768` / compact laptop screens pure 1-screen mixer with zero crowding.
pub(crate) const POTATO_STUDIO_DOCK_MIN_VIEWPORT_H: f32 = 880.0;

/// Pure visibility decision for the Potato Bottom Studio Dock.
pub(crate) fn should_show_potato_studio_dock(
    potato_one_screen: bool,
    dock_enabled: bool,
    viewport_height_px: f32,
) -> bool {
    potato_one_screen
        && dock_enabled
        && viewport_height_px.is_finite()
        && viewport_height_px >= POTATO_STUDIO_DOCK_MIN_VIEWPORT_H
}

fn compact_bit_depth_label(depth: WavBitDepth) -> &'static str {
    match depth {
        WavBitDepth::Pcm16 => "16-bit",
        WavBitDepth::Pcm24 => "24-bit",
        WavBitDepth::Float32 => "32f",
    }
}

fn quick_fx_pill(
    id: &'static str,
    label: &'static str,
    active: bool,
    bypassed: bool,
    p: &Palette,
) -> gpui::Stateful<Div> {
    let (bg, text_col, hover_bg) = if active && !bypassed {
        (alpha(p.accent, 0.20), p.text_accent, alpha(p.accent, 0.28))
    } else if active && bypassed {
        (alpha(p.warn, 0.14), p.warn, alpha(p.warn, 0.22))
    } else {
        (alpha(p.bg_inset, 0.78), p.text_muted, p.bg_hover)
    };
    div()
        .id(id)
        .flex_none()
        .h(px(22.0))
        .px(px(7.0))
        .rounded(px(RADIUS_CONTROL - 1.0))
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(9.5))
        .font_family(MONO_FONT_FAMILY)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(text_col)
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(label)
}

impl MixerView {
    /// Unified calm hairline bottom Studio Dock for tall/maximized Potato consoles.
    pub(crate) fn render_potato_studio_dock(
        &self,
        console_width_px: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let p = self.palette();
        let wide = console_width_px >= 1460.0;
        let soundboard_w = if wide { 340.0 } else { 276.0 };
        let recorder_w = if wide { 312.0 } else { 264.0 };

        let selected_ch = self
            .selected_channel
            .and_then(|id| self.channel(id))
            .or_else(|| self.state.channels.first());

        let spectrum_zone = self.render_dock_spectrum_zone(selected_ch, &p, cx);
        let soundboard_zone = self.render_dock_soundboard_zone(soundboard_w, &p, cx);
        let recorder_zone = self.render_dock_recorder_zone(recorder_w, &p, cx);

        let divider = || div().flex_none().w(px(1.0)).my(px(4.0)).bg(p.border_subtle);

        div()
            .flex_none()
            .w_full()
            .max_w(px(1920.0))
            .mx_auto()
            .h(px(POTATO_STUDIO_DOCK_HEIGHT_PX))
            .px(px(14.0))
            .py(px(12.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_sidebar)
            .border_1()
            .border_color(p.border_subtle)
            .flex()
            .flex_row()
            .items_stretch()
            .gap(px(14.0))
            .child(spectrum_zone)
            .child(divider())
            .child(soundboard_zone)
            .child(divider())
            .child(recorder_zone)
    }

    fn render_dock_spectrum_zone(
        &self,
        selected_ch: Option<&crate::domain::models::ChannelState>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let style = self.settings.potato_spectrum_style;
        let source = self.settings.potato_spectrum_source;
        let use_selected = source == SpectrumSource::Selected && selected_ch.is_some();

        let selected_label = selected_ch.map(|c| c.name.as_str()).unwrap_or("Strip");
        let selected_short: String = if selected_label.chars().count() > 12 {
            let trimmed: String = selected_label.chars().take(11).collect();
            format!("{trimmed}…")
        } else {
            selected_label.to_owned()
        };

        let master_src_act: ViewAction =
            Rc::new(|v, cx| v.set_potato_spectrum_source(SpectrumSource::Master, cx));
        let sel_src_act: ViewAction =
            Rc::new(|v, cx| v.set_potato_spectrum_source(SpectrumSource::Selected, cx));

        let bars_act: ViewAction =
            Rc::new(|v, cx| v.set_potato_spectrum_style(SpectrumStyle::Bars, cx));
        let curve_act: ViewAction =
            Rc::new(|v, cx| v.set_potato_spectrum_style(SpectrumStyle::Curve, cx));
        let mirror_act: ViewAction =
            Rc::new(|v, cx| v.set_potato_spectrum_style(SpectrumStyle::Mirror, cx));

        let header = div()
            .flex_none()
            .h(px(24.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_family(MONO_FONT_FAMILY)
                            .font_weight(FontWeight::BOLD)
                            .text_color(p.text_muted)
                            .child("SPECTRUM"),
                    )
                    .child(segmented_compact(
                        "dock-spec-src",
                        vec![
                            ("Master".into(), !use_selected, master_src_act),
                            (selected_short.into(), use_selected, sel_src_act),
                        ],
                        p,
                        cx,
                    )),
            )
            .child(segmented_compact(
                "dock-spec-style",
                vec![
                    ("Bars".into(), style == SpectrumStyle::Bars, bars_act),
                    ("Curve".into(), style == SpectrumStyle::Curve, curve_act),
                    ("Mirror".into(), style == SpectrumStyle::Mirror, mirror_act),
                ],
                p,
                cx,
            ));

        let show_db_scale = style != SpectrumStyle::Mirror;
        let spectrum_stage = div()
            .relative()
            .flex_1()
            .min_h(px(72.0))
            .w_full()
            .rounded(px(RADIUS_CONTROL))
            .bg(alpha(p.bg_canvas, 0.68))
            .px(px(10.0))
            .pt(px(8.0))
            .pb(px(18.0))
            .overflow_hidden()
            .child(self.meter_cache.live_studio_spectrum(use_selected, style))
            .when(show_db_scale, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(4.0))
                        .bottom(px(18.0))
                        .right(px(8.0))
                        .flex()
                        .flex_col()
                        .justify_between()
                        .items_end()
                        .text_size(px(8.0))
                        .font_family(MONO_FONT_FAMILY)
                        .font_features(tabular_nums())
                        .text_color(alpha(p.text_muted, 0.65))
                        .child("-12")
                        .child("-24")
                        .child("-48"),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(px(10.0))
                    .right(px(10.0))
                    .bottom(px(3.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(8.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(alpha(p.text_muted, 0.72))
                    .child("60 Hz")
                    .child("250 Hz")
                    .child("1 kHz")
                    .child("4 kHz")
                    .child("16 kHz"),
            );

        let fx_bar: Div = if let Some(ch) = selected_ch {
            let id = ch.id;
            let dsp = ch.dsp_chain;
            let bypassed = dsp.dsp_bypass;
            let ch_accent = parse_hex_color(&ch.color_accent, p.accent);
            let ch_name = ch.name.clone();

            div()
                .flex_none()
                .h(px(24.0))
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .flex_none()
                                .size(px(6.0))
                                .rounded(px(RADIUS_PILL))
                                .bg(ch_accent),
                        )
                        .child(
                            div()
                                .min_w(px(0.0))
                                .max_w(px(120.0))
                                .truncate()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .child(ch_name),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    quick_fx_pill(
                                        "dock-fx-nr",
                                        "NR",
                                        dsp.noise_suppression.enabled,
                                        bypassed,
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |view, _, _, cx| {
                                            view.mutate_channel_dsp(
                                                id,
                                                |d| {
                                                    let next = !d.noise_suppression.enabled;
                                                    d.noise_suppression.enabled = next;
                                                    if next {
                                                        d.dsp_bypass = false;
                                                    }
                                                },
                                                cx,
                                            );
                                        },
                                    )),
                                )
                                .child(
                                    quick_fx_pill(
                                        "dock-fx-hpf",
                                        "HPF",
                                        dsp.eq.high_pass.enabled,
                                        bypassed,
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |view, _, _, cx| {
                                            view.mutate_channel_dsp(
                                                id,
                                                |d| {
                                                    let next = !d.eq.high_pass.enabled;
                                                    d.eq.high_pass.enabled = next;
                                                    if next {
                                                        d.dsp_bypass = false;
                                                    }
                                                },
                                                cx,
                                            );
                                        },
                                    )),
                                )
                                .child(
                                    quick_fx_pill("dock-fx-eq", "EQ", dsp.eq.enabled, bypassed, p)
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.mutate_channel_dsp(
                                                id,
                                                |d| {
                                                    let next = !d.eq.enabled;
                                                    d.eq.enabled = next;
                                                    if next {
                                                        d.dsp_bypass = false;
                                                    }
                                                },
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    quick_fx_pill(
                                        "dock-fx-gate",
                                        "Gate",
                                        dsp.noise_gate.enabled,
                                        bypassed,
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |view, _, _, cx| {
                                            view.mutate_channel_dsp(
                                                id,
                                                |d| {
                                                    let next = !d.noise_gate.enabled;
                                                    d.noise_gate.enabled = next;
                                                    if next {
                                                        d.dsp_bypass = false;
                                                    }
                                                },
                                                cx,
                                            );
                                        },
                                    )),
                                )
                                .child(
                                    quick_fx_pill(
                                        "dock-fx-comp",
                                        "Comp",
                                        dsp.compressor.enabled,
                                        bypassed,
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |view, _, _, cx| {
                                            view.mutate_channel_dsp(
                                                id,
                                                |d| {
                                                    let next = !d.compressor.enabled;
                                                    d.compressor.enabled = next;
                                                    if next {
                                                        d.dsp_bypass = false;
                                                    }
                                                },
                                                cx,
                                            );
                                        },
                                    )),
                                )
                                .child(
                                    quick_fx_pill(
                                        "dock-fx-lim",
                                        "Lim",
                                        dsp.limiter.enabled,
                                        bypassed,
                                        p,
                                    )
                                    .on_click(cx.listener(
                                        move |view, _, _, cx| {
                                            view.mutate_channel_dsp(
                                                id,
                                                |d| {
                                                    let next = !d.limiter.enabled;
                                                    d.limiter.enabled = next;
                                                    if next {
                                                        d.dsp_bypass = false;
                                                    }
                                                },
                                                cx,
                                            );
                                        },
                                    )),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .id("dock-fx-bypass")
                                .h(px(22.0))
                                .px(px(7.0))
                                .rounded(px(RADIUS_CONTROL - 1.0))
                                .bg(if bypassed {
                                    alpha(p.warn, 0.20)
                                } else {
                                    alpha(p.bg_inset, 0.65)
                                })
                                .flex()
                                .items_center()
                                .text_size(px(9.5))
                                .font_family(MONO_FONT_FAMILY)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if bypassed { p.warn } else { p.text_muted })
                                .cursor_pointer()
                                .hover(|s| s.bg(p.bg_hover))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.mutate_channel_dsp(
                                        id,
                                        |d| d.dsp_bypass = !d.dsp_bypass,
                                        cx,
                                    );
                                }))
                                .child(if bypassed { "Bypassed" } else { "Bypass" }),
                        )
                        .child(
                            div()
                                .id("dock-fx-open")
                                .h(px(22.0))
                                .px(px(6.0))
                                .rounded(px(RADIUS_CONTROL - 1.0))
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_muted)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |view, _, _, cx| view.open_fx(id, cx)))
                                .child("Full FX")
                                .child(icon(CHEVRON_RIGHT, 10.0, p.text_muted)),
                        ),
                )
        } else {
            div().h(px(24.0))
        };

        div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header)
            .child(spectrum_stage)
            .child(fx_bar)
    }

    fn render_dock_soundboard_zone(
        &self,
        width_px: f32,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let header =
            div()
                .flex_none()
                .h(px(24.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(10.0))
                        .font_family(MONO_FONT_FAMILY)
                        .font_weight(FontWeight::BOLD)
                        .text_color(p.text_muted)
                        .child("SOUNDBOARD"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .id("dock-sb-stop")
                                .h(px(22.0))
                                .px(px(7.0))
                                .rounded(px(RADIUS_CONTROL - 1.0))
                                .bg(alpha(p.bg_inset, 0.78))
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .text_size(px(9.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|view, _, _, cx| view.stop_soundboard(cx)))
                                .child(icon(STOP_SQUARE, 8.5, p.text_muted))
                                .child("Stop"),
                        )
                        .child(
                            div()
                                .id("dock-sb-all")
                                .h(px(22.0))
                                .px(px(6.0))
                                .rounded(px(RADIUS_CONTROL - 1.0))
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_muted)
                                .cursor_pointer()
                                .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.navigate(NavPage::Soundboard, cx)
                                }))
                                .child("All")
                                .child(icon(CHEVRON_RIGHT, 10.0, p.text_muted)),
                        ),
                );

        let pads: Vec<_> = self.sound_pads.iter().take(6).collect();
        let grid: Div = if pads.is_empty() {
            div()
                .flex_1()
                .w_full()
                .rounded(px(RADIUS_CONTROL))
                .bg(alpha(p.bg_inset, 0.48))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(TEXT_CAPTION))
                .text_color(p.text_muted)
                .child("No sound pads configured")
        } else {
            let mut rows = div().flex_1().w_full().flex().flex_col().gap(px(6.0));
            for chunk in pads.chunks(3) {
                let mut row = div().flex_1().w_full().flex().items_stretch().gap(px(6.0));
                for pad in chunk {
                    let pad_id = pad.id.clone();
                    let pad_name = pad.name.clone();
                    let pad_accent = parse_hex_color(&pad.color_accent, p.accent);
                    let flashing = self.flashing_pad_id.as_deref() == Some(pad.id.as_str());
                    let bg = if flashing {
                        alpha(pad_accent, 0.22)
                    } else {
                        p.bg_surface
                    };
                    let route_hint = match (pad.route_to_monitor, pad.route_to_stream) {
                        (true, true) => "A1·B1",
                        (true, false) => "A1",
                        (false, true) => "B1",
                        (false, false) => "Off",
                    };
                    row = row.child(
                        div()
                            .id(ElementId::Name(format!("dock-pad-{pad_id}").into()))
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(9.0))
                            .py(px(7.0))
                            .rounded(px(RADIUS_CONTROL))
                            .bg(bg)
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            .justify_between()
                            .cursor_pointer()
                            .hover(|s| s.bg(p.bg_hover))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.trigger_sound_pad(&pad_id, cx);
                            }))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .flex_none()
                                            .size(px(6.0))
                                            .rounded(px(RADIUS_PILL))
                                            .bg(pad_accent),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(8.5))
                                            .font_family(MONO_FONT_FAMILY)
                                            .text_color(p.text_muted)
                                            .child(route_hint),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .truncate()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_primary)
                                    .child(pad_name),
                            ),
                    );
                }
                for _ in chunk.len()..3 {
                    row = row.child(div().flex_1().min_w(px(0.0)));
                }
                rows = rows.child(row);
            }
            rows
        };

        div()
            .flex_none()
            .w(px(width_px))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header)
            .child(grid)
    }

    fn render_dock_recorder_zone(&self, width_px: f32, p: &Palette, cx: &mut Context<Self>) -> Div {
        let rec = self.recorder.is_recording;
        let source = if rec {
            self.recorder.source
        } else {
            self.effective_record_source()
        };
        let depth = if rec {
            self.recorder.bit_depth
        } else {
            self.record_bit_depth
        };

        let header = div()
            .flex_none()
            .h(px(24.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().size(px(6.0)).rounded(px(RADIUS_PILL)).bg(if rec {
                        p.danger
                    } else {
                        alpha(p.text_muted, 0.55)
                    }))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_family(MONO_FONT_FAMILY)
                            .font_weight(FontWeight::BOLD)
                            .text_color(if rec { p.danger } else { p.text_muted })
                            .child(if rec { "RECORDING" } else { "TAPE RECORDER" }),
                    ),
            )
            .child(
                div()
                    .id("dock-rec-open")
                    .h(px(22.0))
                    .px(px(6.0))
                    .rounded(px(RADIUS_CONTROL - 1.0))
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_muted)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.bg_hover).text_color(p.text_primary))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|view, _, _, cx| view.navigate(NavPage::Recorder, cx)))
                    .child("Library")
                    .child(icon(CHEVRON_RIGHT, 10.0, p.text_muted)),
            );

        let a1_act: ViewAction = Rc::new(|v, cx| v.set_record_source(RecordingSource::Monitor, cx));
        let b1_act: ViewAction = Rc::new(|v, cx| v.set_record_source(RecordingSource::Stream, cx));
        let both_act: ViewAction = Rc::new(|v, cx| v.set_record_source(RecordingSource::Both, cx));

        let format_caption = format!(
            "{:.0}k · {}",
            self.engine_status.sample_rate as f32 / 1000.0,
            compact_bit_depth_label(depth)
        );
        let source_row = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(segmented_compact(
                "dock-rec-src",
                vec![
                    ("A1".into(), source == RecordingSource::Monitor, a1_act),
                    ("B1".into(), source == RecordingSource::Stream, b1_act),
                    ("Both".into(), source == RecordingSource::Both, both_act),
                ],
                p,
                cx,
            ))
            .child(
                div()
                    .text_size(px(9.5))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child(format_caption),
            );

        let meter_lane = div()
            .flex_none()
            .w_full()
            .px(px(8.0))
            .py(px(7.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(alpha(p.bg_canvas, 0.68))
            .child(self.meter_cache.live_recorder_meter(source, false));

        let last_name = self
            .recorder
            .last_file
            .as_deref()
            .and_then(|f| Path::new(f).file_name().and_then(|n| n.to_str()))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{} saved take(s)", self.recordings.len()));

        let action_row = div()
            .flex_1()
            .w_full()
            .flex()
            .items_end()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(17.0))
                            .font_family(MONO_FONT_FAMILY)
                            .font_features(tabular_nums())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if rec { p.danger } else { p.text_primary })
                            .child(format_duration_ms(self.recorder.elapsed_ms)),
                    )
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_size(px(9.5))
                            .text_color(p.text_muted)
                            .child(last_name),
                    ),
            )
            .child(
                div()
                    .id("dock-rec-toggle")
                    .flex_none()
                    .h(px(32.0))
                    .px(px(14.0))
                    .rounded(px(RADIUS_CONTROL))
                    .bg(if rec {
                        alpha(p.danger, 0.22)
                    } else {
                        p.bg_surface
                    })
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if rec { p.danger } else { p.text_primary })
                    .cursor_pointer()
                    .hover(move |s| {
                        s.bg(if rec {
                            alpha(p.danger, 0.30)
                        } else {
                            p.bg_hover
                        })
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_recording(cx)))
                    .child(icon(
                        if rec { STOP_SQUARE } else { RECORD_DOT },
                        11.5,
                        p.danger,
                    ))
                    .child(if rec { "Stop" } else { "Record" }),
            );

        div()
            .flex_none()
            .w(px(width_px))
            .h_full()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(header)
            .child(source_row)
            .child(meter_lane)
            .child(action_row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_dock_auto_shows_only_on_tall_potato_viewports_when_enabled() {
        assert!(!should_show_potato_studio_dock(false, true, 1080.0));
        assert!(!should_show_potato_studio_dock(true, false, 1080.0));
        assert!(!should_show_potato_studio_dock(true, true, 768.0));
        assert!(!should_show_potato_studio_dock(true, true, 879.0));
        assert!(!should_show_potato_studio_dock(true, true, f32::NAN));
        assert!(should_show_potato_studio_dock(true, true, 880.0));
        assert!(should_show_potato_studio_dock(true, true, 1080.0));
    }
}
