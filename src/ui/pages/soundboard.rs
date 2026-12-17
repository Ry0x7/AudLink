//! Soundboard page: colorful Apple-Pro pad grid, 1-click trigger with finite `ease_out_quint()`
//! press highlight flash, Monitor/Stream routing toggles, volume, and custom WAV pads.

use std::path::Path;
use std::time::Duration;

use gpui::{
    div, ease_out_quint, prelude::*, px, Animation, AnimationExt, Context, Div, ElementId,
    FontWeight, IntoElement, MouseButton, Stateful,
};

use crate::domain::models::{SoundPad, MAX_GAIN_DB, MIN_GAIN_DB};
use crate::ui::components::controls::{
    button, danger_icon_button, primary_button, slider, text_input, toggle_pill, SliderInput,
    TextFieldId,
};
use crate::ui::design::icons::{
    icon, BROADCAST, HEADPHONES, PAD_GRID, PLAY, PLUS, REFRESH, STOP_SQUARE, TRASH,
};
use crate::ui::design::theme::{alpha, ink_on, parse_hex_color, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_BODY, TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE,
    TEXT_SECTION,
};
use crate::ui::model::{format_db, format_percent, gain_db_to_ratio, ratio_to_gain_db};
use crate::ui::pages::{page_column, page_scaffold};
use crate::ui::state::MixerView;

/// Apple-Pro accent swatches offered when adding a custom WAV pad.
const PAD_SWATCHES: [&str; 6] = [
    "#0A84FF", "#30D158", "#FF9F0A", "#FF453A", "#BF5AF2", "#64D2FF",
];

fn pad_source_label(pad: &SoundPad) -> String {
    if let Some(path) = &pad.file_path {
        Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path)
            .to_owned()
    } else if let Some(synth) = &pad.builtin_synth {
        format!("Built-in · {}", synth.replace('_', " "))
    } else {
        "Unassigned".to_owned()
    }
}

impl MixerView {
    pub(crate) fn render_soundboard_page(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let pro = self.is_pro();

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
                            .child(icon(PAD_GRID, 20.0, p.accent)),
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
                                    .child("Soundboard"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .text_color(p.text_secondary)
                                    .child(format!(
                                        "One-click audio pads routed to {}, {}, or any active output mix",
                                        self.state.master.monitor_display_name(),
                                        self.state.master.stream_display_name()
                                    )),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        button(
                            "sb-add-toggle",
                            Some(PLUS),
                            if self.pad_form_open {
                                "Close Form"
                            } else {
                                "Add WAV Pad"
                            },
                            &p,
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.pad_form_open = !view.pad_form_open;
                            if view.pad_form_open {
                                view.focus_text_field(TextFieldId::PadName, cx);
                            } else {
                                view.blur_text_field(cx);
                            }
                            cx.notify();
                        })),
                    )
                    .child(
                        div()
                            .id("sb-stop-all")
                            .flex_none()
                            .h(px(30.0))
                            .px(px(14.0))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .rounded(px(RADIUS_CONTROL))
                            .bg(p.danger)
                            .text_color(ink_on(p.danger))
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.9))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|view, _, _, cx| view.stop_soundboard(cx)))
                            .child(icon(STOP_SQUARE, 13.0, ink_on(p.danger)))
                            .child("Stop All"),
                    ),
            );

        let add_form = self.pad_form_open.then(|| self.render_add_pad_form(&p, cx));

        let pads_body: gpui::AnyElement = if self.sound_pads.is_empty() {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.0))
                .py(px(48.0))
                .child(
                    div()
                        .text_size(px(TEXT_SECTION))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("No sound pads configured"),
                )
                .child(
                    div()
                        .text_size(px(TEXT_CONTROL))
                        .text_color(p.text_secondary)
                        .child("Add a WAV file pad or restore the 6 built-in studio sounds."),
                )
                .child(
                    button(
                        "sb-restore-starters",
                        Some(REFRESH),
                        "Restore Starter Pads",
                        &p,
                    )
                    .on_click(cx.listener(|view, _, _, cx| view.restore_starter_pads(cx))),
                )
                .into_any_element()
        } else {
            let mut grid = div().flex().flex_col().gap(px(12.0));
            for chunk in self.sound_pads.chunks(3) {
                let mut row = div().flex().flex_row().gap(px(12.0));
                for pad in chunk {
                    row = row.child(self.render_pad_card(pad, pro, &p, cx));
                }
                for _ in chunk.len()..3 {
                    row = row.child(div().flex_1().min_w(px(0.0)));
                }
                grid = grid.child(row);
            }
            grid.into_any_element()
        };

        page_scaffold(
            "soundboard-page",
            page_column()
                .child(header)
                .children(add_form)
                .child(pads_body),
        )
    }

    fn render_add_pad_form(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let mut swatches = div().flex().items_center().gap(px(6.0));
        for (idx, hex) in PAD_SWATCHES.iter().enumerate() {
            let color = parse_hex_color(hex, p.accent);
            let active = self.pad_color_draft.eq_ignore_ascii_case(hex);
            let chosen = (*hex).to_owned();
            swatches = swatches.child(
                div()
                    .id(ElementId::Name(format!("pad-swatch-{idx}").into()))
                    .size(px(20.0))
                    .rounded(px(RADIUS_PILL))
                    .bg(color)
                    .border_2()
                    .border_color(if active {
                        if p.is_dark {
                            p.white
                        } else {
                            p.text_primary
                        }
                    } else {
                        alpha(color, 0.35)
                    })
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.pad_color_draft = chosen.clone();
                        cx.notify();
                    })),
            );
        }

        div()
            .p(px(18.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(alpha(p.accent, 0.4))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(TEXT_CONTROL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("New WAV Sound Pad"),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().w(px(200.0)).child(text_input(
                        "pad-name-input",
                        TextFieldId::PadName,
                        &self.pad_name_draft,
                        "Pad name (e.g. Applause)",
                        None,
                        self.focused_field == Some(TextFieldId::PadName),
                        p,
                        cx,
                    )))
                    .child(div().flex_1().child(text_input(
                        "pad-path-input",
                        TextFieldId::PadPath,
                        &self.pad_path_draft,
                        r"Full path to .wav file (Ctrl+V to paste)",
                        None,
                        self.focused_field == Some(TextFieldId::PadPath),
                        p,
                        cx,
                    ))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_secondary)
                                    .child("Accent"),
                            )
                            .child(swatches),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                button("pad-cancel", None, "Cancel", p).on_click(cx.listener(
                                    |view, _, _, cx| {
                                        view.pad_form_open = false;
                                        view.blur_text_field(cx);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(primary_button("pad-submit", "Add Pad", p).on_click(
                                cx.listener(|view, _, _, cx| view.add_wav_pad_from_draft(cx)),
                            )),
                    ),
            )
    }

    fn render_pad_card(
        &self,
        pad: &SoundPad,
        pro: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let accent = parse_hex_color(&pad.color_accent, p.accent);
        let pad_id = pad.id.clone();
        let flashing = self.flashing_pad_id.as_deref() == Some(pad.id.as_str());
        let vol_readout = if pro {
            format_db(pad.volume_db)
        } else {
            format_percent(pad.volume_db)
        };

        let id_trig = pad_id.clone();
        let id_mon = pad_id.clone();
        let id_str = pad_id.clone();
        let id_vol = pad_id.clone();
        let id_del = pad_id.clone();
        let cur_vol = pad.volume_db;

        let flash_overlay = flashing.then(|| {
            div()
                .absolute()
                .inset_0()
                .rounded(px(RADIUS_CARD))
                .border_2()
                .border_color(accent)
                .bg(alpha(accent, 0.24))
                .with_animation(
                    ElementId::Name(format!("pad-flash-{}", self.pad_flash_nonce).into()),
                    Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
                    |el, delta| el.opacity(1.0 - delta),
                )
        });

        div()
            .id(ElementId::Name(format!("pad-card-{}", pad.id).into()))
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(alpha(accent, 0.35))
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(div().h(px(4.0)).w_full().bg(accent))
            .child(
                div()
                    .id(ElementId::Name(format!("pad-trigger-{}", pad.id).into()))
                    .p(px(14.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .bg(alpha(accent, 0.08))
                    .cursor_pointer()
                    .hover(|s| s.bg(alpha(accent, 0.16)))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.trigger_sound_pad(&id_trig, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .size(px(30.0))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(RADIUS_CONTROL))
                                    .bg(alpha(accent, 0.22))
                                    .child(icon(PLAY, 14.0, accent)),
                            )
                            .when_some(pad.hotkey.clone(), |d, hk| {
                                d.child(
                                    div()
                                        .px(px(7.0))
                                        .h(px(20.0))
                                        .flex()
                                        .items_center()
                                        .rounded(px(RADIUS_PILL))
                                        .bg(p.bg_elevated)
                                        .text_size(px(10.5))
                                        .text_color(p.text_secondary)
                                        .child(hk),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(TEXT_BODY))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.text_primary)
                                    .child(pad.name.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(TEXT_CAPTION))
                                    .text_color(p.text_muted)
                                    .child(pad_source_label(pad)),
                            ),
                    ),
            )
            .child(
                div()
                    .px(px(12.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(p.bg_subtle)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().flex_1().min_w(px(60.0)).child(slider(
                                ElementId::Name(format!("pad-vol-{}", pad.id).into()),
                                false,
                                gain_db_to_ratio(pad.volume_db),
                                accent,
                                p,
                                cx,
                                move |view, input, cx| {
                                    let next = match input {
                                        SliderInput::Set(r) => ratio_to_gain_db(r),
                                        SliderInput::Step(d) => {
                                            ((cur_vol.max(-60.0) + d * 1.5) * 10.0).round() / 10.0
                                        }
                                        SliderInput::Reset => -6.0,
                                    }
                                    .clamp(MIN_GAIN_DB, MAX_GAIN_DB);
                                    view.set_sound_pad_volume(&id_vol, next, cx);
                                },
                            )))
                            .child(
                                div()
                                    .w(px(50.0))
                                    .text_right()
                                    .text_size(px(TEXT_CAPTION))
                                    .font_family(MONO_FONT_FAMILY)
                                    .font_features(tabular_nums())
                                    .text_color(p.text_secondary)
                                    .child(vol_readout),
                            ),
                    )
                    .child({
                        let mon_name = self.state.master.monitor_display_name().to_owned();
                        let str_name = self.state.master.stream_display_name().to_owned();
                        let mut route_pills = div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                toggle_pill(
                                    ElementId::Name(format!("pad-mon-{}", pad.id).into()),
                                    mon_name,
                                    pad.route_to_monitor,
                                    p.accent,
                                    p,
                                )
                                .gap(px(4.0))
                                .child(icon(
                                    HEADPHONES,
                                    11.0,
                                    if pad.route_to_monitor {
                                        ink_on(p.accent)
                                    } else {
                                        p.text_muted
                                    },
                                ))
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.toggle_sound_pad_route(&id_mon, true, cx);
                                    },
                                )),
                            )
                            .child(
                                toggle_pill(
                                    ElementId::Name(format!("pad-str-{}", pad.id).into()),
                                    str_name,
                                    pad.route_to_stream,
                                    p.success,
                                    p,
                                )
                                .gap(px(4.0))
                                .child(icon(
                                    BROADCAST,
                                    11.0,
                                    if pad.route_to_stream {
                                        ink_on(p.success)
                                    } else {
                                        p.text_muted
                                    },
                                ))
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.toggle_sound_pad_route(&id_str, false, cx);
                                    },
                                )),
                            );
                        for mix in &self.state.custom_mixes {
                            let mix_id = mix.id;
                            let active = pad.custom_mix_ids.contains(&mix_id);
                            let mix_tint = parse_hex_color(&mix.color_accent, p.warn);
                            let pad_id_c = pad.id.clone();
                            route_pills = route_pills.child(
                                toggle_pill(
                                    ElementId::Name(format!("pad-cmix-{}-{mix_id}", pad.id).into()),
                                    mix.name.clone(),
                                    active,
                                    mix_tint,
                                    p,
                                )
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.toggle_sound_pad_custom_mix(&pad_id_c, mix_id, cx);
                                    },
                                )),
                            );
                        }
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(route_pills)
                            .child(
                                danger_icon_button(
                                    ElementId::Name(format!("pad-del-{}", pad.id).into()),
                                    TRASH,
                                    p.text_muted,
                                    p,
                                )
                                .size(px(24.0))
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.delete_sound_pad(&id_del, cx);
                                    },
                                )),
                            )
                    }),
            )
            .children(flash_overlay)
    }
}
