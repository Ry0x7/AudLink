//! Studio Tape Recorder page (Voicemeeter Banana-inspired): Source Bus selector, prominent
//! Record/Stop deck, tabular MM:SS timer, live bus meters, and WAV library with 1-click preview.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, IntoElement, MouseButton, Stateful,
};

use crate::domain::models::{MixColumnId, RecordingFileInfo, RecordingSource, WavBitDepth};
use crate::ui::components::controls::{button, icon_button, segmented, ViewAction};
use crate::ui::components::meter_bar::horizontal_meter;
use crate::ui::design::icons::{
    icon, FOLDER, PLAY, RECORD_DOT, REFRESH, STOP_SQUARE, TAPE_REEL, TRASH,
};
use crate::ui::design::theme::{alpha, Palette};
use crate::ui::design::tokens::{RADIUS_CARD, RADIUS_CONTROL, RADIUS_PILL};
use crate::ui::design::typography::{
    tabular_nums, MONO_FONT_FAMILY, TEXT_BODY, TEXT_CAPTION, TEXT_CONTROL, TEXT_PAGE_TITLE,
    TEXT_SECTION,
};
use crate::ui::model::{format_bytes, format_db, format_duration_ms};
use crate::ui::pages::{page_column, page_scaffold};
use crate::ui::state::MixerView;

impl MixerView {
    pub(crate) fn render_recorder_page(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let pro = self.is_pro();
        let rec = self.recorder.is_recording;
        let source = if rec {
            self.recorder.source
        } else {
            self.effective_record_source()
        };
        let bit_depth = if rec {
            self.recorder.bit_depth
        } else {
            self.record_bit_depth
        };
        let meter = self.reading_for_recording_source(source);

        let source_label = match source {
            RecordingSource::Monitor => self.state.master.monitor_display_name().to_owned(),
            RecordingSource::Stream => self.state.master.stream_display_name().to_owned(),
            RecordingSource::Both => format!(
                "Both ({} + {})",
                self.state.master.monitor_display_name(),
                self.state.master.stream_display_name()
            ),
            RecordingSource::Custom { id } => self
                .state
                .custom_mixes
                .iter()
                .find(|m| m.id == id)
                .map_or_else(|| "Custom Mix".to_owned(), |m| m.name.clone()),
        };

        // Dynamically reflect every active mix (renamed My Mix / IEM, Both, plus all Custom Mixes like MicFX).
        let mut source_options: Vec<(gpui::SharedString, bool, ViewAction)> = Vec::new();
        for col in self.state.ordered_visible_mix_columns() {
            match col {
                MixColumnId::Monitor => {
                    let act: ViewAction =
                        Rc::new(|v, cx| v.set_record_source(RecordingSource::Monitor, cx));
                    source_options.push((
                        self.state.master.monitor_display_name().to_owned().into(),
                        source == RecordingSource::Monitor,
                        act,
                    ));
                }
                MixColumnId::Stream => {
                    let act: ViewAction =
                        Rc::new(|v, cx| v.set_record_source(RecordingSource::Stream, cx));
                    source_options.push((
                        self.state.master.stream_display_name().to_owned().into(),
                        source == RecordingSource::Stream,
                        act,
                    ));
                }
                MixColumnId::Custom { id } => {
                    if let Some(mix) = self.state.custom_mixes.iter().find(|m| m.id == id) {
                        let act: ViewAction = Rc::new(move |v, cx| {
                            v.set_record_source(RecordingSource::Custom { id }, cx);
                        });
                        source_options.push((
                            mix.name.clone().into(),
                            source == RecordingSource::Custom { id },
                            act,
                        ));
                    }
                }
            }
        }
        let both_act: ViewAction = Rc::new(|v, cx| v.set_record_source(RecordingSource::Both, cx));
        source_options.push(("Both".into(), source == RecordingSource::Both, both_act));

        let depth_16: ViewAction = Rc::new(|v, cx| v.set_record_bit_depth(WavBitDepth::Pcm16, cx));
        let depth_24: ViewAction = Rc::new(|v, cx| v.set_record_bit_depth(WavBitDepth::Pcm24, cx));
        let depth_32f: ViewAction =
            Rc::new(|v, cx| v.set_record_bit_depth(WavBitDepth::Float32, cx));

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
                            .bg(alpha(if rec { p.danger } else { p.accent }, 0.16))
                            .child(icon(TAPE_REEL, 20.0, if rec { p.danger } else { p.accent })),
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
                                    .child("Studio Recorder"),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CONTROL))
                                    .text_color(p.text_secondary)
                                    .child(format!(
                                        "Lossless {} WAV tape deck with lock-free capture from any active mix",
                                        bit_depth.label()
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
                        button("recp-refresh", Some(REFRESH), "Refresh", &p)
                            .on_click(cx.listener(|view, _, _, cx| view.refresh_recordings(cx))),
                    )
                    .child(
                        button("recp-folder", Some(FOLDER), "Open Folder", &p).on_click(
                            cx.listener(|view, _, _, cx| view.open_recordings_folder(cx)),
                        ),
                    ),
            );

        let rec_button = div()
            .id("recp-transport-btn")
            .h(px(44.0))
            .px(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .rounded(px(RADIUS_PILL))
            .text_size(px(TEXT_BODY))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .map(|d| {
                if rec {
                    d.bg(p.danger)
                        .text_color(p.white)
                        .hover(|s| s.opacity(0.9))
                        .child(icon(STOP_SQUARE, 16.0, p.white))
                        .child("Stop Recording")
                } else {
                    d.bg(p.danger)
                        .text_color(p.white)
                        .hover(|s| s.opacity(0.9))
                        .child(icon(RECORD_DOT, 16.0, p.white))
                        .child("Start Recording")
                }
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|view, _, _, cx| view.toggle_recording(cx)));

        let active_meta = if rec {
            self.recorder
                .active_file
                .clone()
                .unwrap_or_else(|| "Recording in progress...".to_owned())
        } else {
            format!(
                "{} Hz · {} stereo · Saving to {}",
                self.engine_status.sample_rate,
                bit_depth.label(),
                self.recordings_dir().display()
            )
        };

        let deck_card = div()
            .p(px(18.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.bg_surface)
            .border_1()
            .border_color(if rec {
                alpha(p.danger, 0.5)
            } else {
                p.border_subtle
            })
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(14.0))
                            .child(rec_button)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .size(px(8.0))
                                                    .rounded(px(RADIUS_PILL))
                                                    .bg(if rec { p.danger } else { p.text_muted }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(28.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .font_family(MONO_FONT_FAMILY)
                                                    .font_features(tabular_nums())
                                                    .text_color(if rec {
                                                        p.text_primary
                                                    } else {
                                                        p.text_secondary
                                                    })
                                                    .child(format_duration_ms(
                                                        self.recorder.elapsed_ms,
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(TEXT_CAPTION))
                                            .text_color(p.text_muted)
                                            .child(active_meta),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap(px(8.0))
                            .when(rec, |d| d.opacity(0.55))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_end()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(TEXT_CAPTION))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text_muted)
                                            .child("Source Mix"),
                                    )
                                    .child(segmented("recp-source", source_options, &p, cx)),
                            )
                            .when(pro, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .text_size(px(TEXT_CAPTION))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(p.text_muted)
                                                .child("Format"),
                                        )
                                        .child(segmented(
                                            "recp-bit-depth",
                                            vec![
                                                (
                                                    "16-bit PCM".into(),
                                                    bit_depth == WavBitDepth::Pcm16,
                                                    depth_16,
                                                ),
                                                (
                                                    "24-bit PCM".into(),
                                                    bit_depth == WavBitDepth::Pcm24,
                                                    depth_24,
                                                ),
                                                (
                                                    "32-bit Float".into(),
                                                    bit_depth == WavBitDepth::Float32,
                                                    depth_32f,
                                                ),
                                            ],
                                            &p,
                                            cx,
                                        )),
                                )
                            }),
                    ),
            )
            .child(
                div()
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
                                    .text_color(p.text_muted)
                                    .child(format!("{source_label} Input Level")),
                            )
                            .child(
                                div()
                                    .text_size(px(TEXT_CAPTION))
                                    .font_family(MONO_FONT_FAMILY)
                                    .font_features(tabular_nums())
                                    .text_color(p.text_muted)
                                    .child(if pro {
                                        format!(
                                            "{} frames · {} dropped",
                                            self.recorder.frames_written,
                                            self.recorder.dropped_frames
                                        )
                                    } else {
                                        format!("{} frames", self.recorder.frames_written)
                                    }),
                            ),
                    )
                    .child(horizontal_meter(meter, &p))
                    .when(pro, |d| {
                        let peak_max = meter.peak_left_db.max(meter.peak_right_db);
                        let headroom = (-peak_max).max(0.0);
                        d.child(
                            div()
                                .pt(px(2.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.0))
                                .text_size(px(11.0))
                                .font_family(MONO_FONT_FAMILY)
                                .font_features(tabular_nums())
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(12.0))
                                        .text_color(p.text_secondary)
                                        .child(format!(
                                            "Peak L {} / R {}",
                                            format_db(meter.peak_left_db),
                                            format_db(meter.peak_right_db)
                                        ))
                                        .child(format!(
                                            "RMS L {} / R {}",
                                            format_db(meter.rms_left_db),
                                            format_db(meter.rms_right_db)
                                        )),
                                )
                                .child(
                                    div()
                                        .text_color(if meter.clipping {
                                            p.danger
                                        } else if headroom < 3.0 {
                                            p.warn
                                        } else {
                                            p.success
                                        })
                                        .child(if meter.clipping {
                                            "CLIP!".to_owned()
                                        } else {
                                            format!("Headroom {headroom:.1} dB")
                                        }),
                                ),
                        )
                    }),
            );

        let mut library = div()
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
                                    .text_size(px(TEXT_SECTION))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Saved Recordings"),
                            )
                            .child(
                                div()
                                    .px(px(7.0))
                                    .h(px(18.0))
                                    .flex()
                                    .items_center()
                                    .rounded(px(RADIUS_PILL))
                                    .bg(p.bg_elevated)
                                    .text_size(px(TEXT_CAPTION))
                                    .font_family(MONO_FONT_FAMILY)
                                    .font_features(tabular_nums())
                                    .text_color(p.text_secondary)
                                    .child(format!("{}", self.recordings.len())),
                            ),
                    )
                    .when(self.previewing_recording.is_some(), |d| {
                        d.child(
                            button("recp-stop-preview", Some(STOP_SQUARE), "Stop Preview", &p)
                                .on_click(cx.listener(|view, _, _, cx| view.stop_preview(cx))),
                        )
                    }),
            );

        if self.recordings.is_empty() {
            library = library.child(
                div()
                    .py(px(28.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(TEXT_CONTROL))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_secondary)
                            .child("No recordings yet"),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(p.text_muted)
                            .child("Press Start Recording above to capture a WAV track."),
                    ),
            );
        } else {
            let mut rows = div().flex().flex_col().gap(px(6.0));
            for (idx, item) in self.recordings.iter().enumerate() {
                rows = rows.child(self.render_recording_row(idx, item, &p, cx));
            }
            library = library.child(rows);
        }

        page_scaffold(
            "recorder-page",
            page_column().child(header).child(deck_card).child(library),
        )
    }

    fn render_recording_row(
        &self,
        idx: usize,
        item: &RecordingFileInfo,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_playing = self.previewing_recording.as_deref() == Some(item.file_name.as_str());
        let name_play = item.file_name.clone();
        let path_play = item.path.clone();
        let name_del = item.file_name.clone();

        div()
            .id(ElementId::Name(format!("rec-row-{idx}").into()))
            .px(px(12.0))
            .py(px(9.0))
            .rounded(px(RADIUS_CONTROL))
            .bg(if is_playing {
                alpha(p.accent, 0.12)
            } else {
                p.bg_inset
            })
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .id(ElementId::Name(format!("rec-play-{idx}").into()))
                    .size(px(28.0))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_PILL))
                    .bg(if is_playing { p.accent } else { p.bg_elevated })
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.previewing_recording.as_deref() == Some(name_play.as_str()) {
                            view.stop_preview(cx);
                        } else {
                            view.preview_recording(&name_play, &path_play, cx);
                        }
                    }))
                    .child(icon(
                        if is_playing { STOP_SQUARE } else { PLAY },
                        12.0,
                        if is_playing { p.white } else { p.text_primary },
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(TEXT_CONTROL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_primary)
                    .child(item.file_name.clone()),
            )
            .child(
                div()
                    .w(px(62.0))
                    .text_right()
                    .text_size(px(TEXT_CAPTION))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_secondary)
                    .child(format_duration_ms(item.duration_ms)),
            )
            .child(
                div()
                    .w(px(68.0))
                    .text_right()
                    .text_size(px(TEXT_CAPTION))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.text_muted)
                    .child(format_bytes(item.size_bytes)),
            )
            .child(
                icon_button(
                    ElementId::Name(format!("rec-del-{idx}").into()),
                    TRASH,
                    p.text_muted,
                    p,
                )
                .size(px(26.0))
                .hover(|s| s.bg(alpha(p.danger, 0.14)))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.delete_recording(&name_del, cx);
                })),
            )
    }
}
