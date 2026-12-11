//! Studio Tape Recorder page (Voicemeeter Banana-inspired): Source Bus selector, prominent
//! Record/Stop deck, tabular MM:SS timer, live bus meters, and WAV library with 1-click preview.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, Context, Div, ElementId, FontWeight, IntoElement, MouseButton, Stateful,
};

use crate::domain::models::{OutputBus, RecordingFileInfo};
use crate::ui::controls::{button, icon_button, segmented, ViewAction};
use crate::ui::icons::{icon, FOLDER, PLAY, RECORD_DOT, REFRESH, STOP_SQUARE, TAPE_REEL, TRASH};
use crate::ui::meter_bar::horizontal_meter;
use crate::ui::mixer_view::MixerView;
use crate::ui::theme::{
    alpha, format_bytes, format_duration_ms, tabular_nums, Palette, RADIUS_CARD, RADIUS_CONTROL,
    RADIUS_PILL,
};

impl MixerView {
    pub(crate) fn render_recorder_page(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette();
        let rec = self.recorder.is_recording;
        let source = self.record_source;
        let meter = match source {
            OutputBus::Stream => self.meters.stream_master,
            OutputBus::Monitor => self.meters.monitor_master,
        };

        let from_stream: ViewAction = Rc::new(|v, cx| v.set_record_source(OutputBus::Stream, cx));
        let from_mix: ViewAction = Rc::new(|v, cx| v.set_record_source(OutputBus::Monitor, cx));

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
                            .size(px(36.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(9.0))
                            .bg(alpha(if rec { p.red } else { p.blue }, 0.14))
                            .child(icon(TAPE_REEL, 18.0, if rec { p.red } else { p.blue })),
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
                                    .child("Studio Recorder"),
                            )
                            .child(
                                div().text_size(px(12.0)).text_color(p.ink2).child(
                                    "Lossless 16-bit PCM WAV tape deck with lock-free capture",
                                ),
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
            .text_size(px(14.0))
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .map(|d| {
                if rec {
                    d.bg(p.red)
                        .text_color(p.white)
                        .hover(|s| s.opacity(0.9))
                        .child(icon(STOP_SQUARE, 16.0, p.white))
                        .child("Stop Recording")
                } else {
                    d.bg(p.red)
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
                "{} Hz stereo · Saving to {}",
                self.engine_status.sample_rate,
                self.recordings_dir().display()
            )
        };

        let deck_card = div()
            .p(px(18.0))
            .rounded(px(RADIUS_CARD))
            .bg(p.card)
            .border_1()
            .border_color(if rec { alpha(p.red, 0.5) } else { p.hairline })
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
                                                    .bg(if rec { p.red } else { p.ink3 }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(28.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .font_features(tabular_nums())
                                                    .text_color(if rec { p.ink } else { p.ink2 })
                                                    .child(format_duration_ms(
                                                        self.recorder.elapsed_ms,
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(p.ink3)
                                            .child(active_meta),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap(px(6.0))
                            .when(rec, |d| d.opacity(0.55))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.ink3)
                                    .child("Source Bus"),
                            )
                            .child(segmented(
                                "recp-source",
                                vec![
                                    (
                                        "Stream Mix".into(),
                                        source == OutputBus::Stream,
                                        from_stream,
                                    ),
                                    ("My Mix".into(), source == OutputBus::Monitor, from_mix),
                                ],
                                &p,
                                cx,
                            )),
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
                            .child(div().text_size(px(11.0)).text_color(p.ink3).child(
                                if source == OutputBus::Stream {
                                    "Stream Mix Input Level"
                                } else {
                                    "My Mix Input Level"
                                },
                            ))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_features(tabular_nums())
                                    .text_color(p.ink3)
                                    .child(format!("{} frames", self.recorder.frames_written)),
                            ),
                    )
                    .child(horizontal_meter(meter, &p)),
            );

        let mut library = div()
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_size(px(13.5))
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
                                    .bg(p.elevated)
                                    .text_size(px(11.0))
                                    .font_features(tabular_nums())
                                    .text_color(p.ink2)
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
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.ink2)
                            .child("No recordings yet"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(p.ink3)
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

        div()
            .id("recorder-page")
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_y_scroll()
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(header)
            .child(deck_card)
            .child(library)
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
                alpha(p.blue, 0.12)
            } else {
                p.inset
            })
            .border_1()
            .border_color(if is_playing {
                alpha(p.blue, 0.45)
            } else {
                p.subtle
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
                    .bg(if is_playing { p.blue } else { p.elevated })
                    .border_1()
                    .border_color(if is_playing { p.blue } else { p.hairline })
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
                        if is_playing { p.white } else { p.ink },
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ink)
                    .child(item.file_name.clone()),
            )
            .child(
                div()
                    .w(px(62.0))
                    .text_right()
                    .text_size(px(11.5))
                    .font_features(tabular_nums())
                    .text_color(p.ink2)
                    .child(format_duration_ms(item.duration_ms)),
            )
            .child(
                div()
                    .w(px(68.0))
                    .text_right()
                    .text_size(px(11.5))
                    .font_features(tabular_nums())
                    .text_color(p.ink3)
                    .child(format_bytes(item.size_bytes)),
            )
            .child(
                icon_button(
                    ElementId::Name(format!("rec-del-{idx}").into()),
                    TRASH,
                    p.ink3,
                    p,
                )
                .size(px(26.0))
                .hover(|s| s.bg(alpha(p.red, 0.14)))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.delete_recording(&name_del, cx);
                })),
            )
    }
}
