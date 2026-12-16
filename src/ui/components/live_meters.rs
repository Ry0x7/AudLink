//! Decoupled, event-driven GPUI entities for live VU meters, 32-band FFT spectrums,
//! capsule fader overlays, Pro peak-hold badges, compressor GR bars, and recorder meters.
//!
//! Incoming 60 Hz audio meter snapshots update ONLY [`MeterStore`] and its mounted leaf
//! canvas entities — `MixerView::render` is never woken on meter ticks, eliminating
//! full-window DOM rebuilds, hover/click glitches, and spectrum jitter while keeping
//! silent/hidden idle CPU strictly at zero.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, div, prelude::*, px, Bounds, Context, ElementId, Entity, Hsla, IntoElement,
    MouseButton, Pixels, Render, Window,
};

use crate::domain::models::{
    ChannelId, MeterReading, MeterSnapshot, MixColumnId, MixId, MixerState, OutputBus,
    RecordingSource, SpectrumData, MIN_GAIN_DB,
};
use crate::domain::service::MixerService;
use crate::system::settings::SpectrumStyle;
use crate::ui::components::capsule_fader::{
    paint_capsule, COMPACT_INSET, COMPACT_THUMB, COMPACT_TRACK_H, INSET, THUMB, TRACK_H,
};
use crate::ui::components::controls::{slider_gestures, SliderHandler, SliderInput};
use crate::ui::components::meter_bar::{gr_bar, horizontal_meter, vertical_meter};
use crate::ui::components::spectrum_view::{
    paint_eco_spectrum_floor, paint_spectrum_bands, paint_studio_spectrum,
};
use crate::ui::design::theme::{alpha, Palette};
use crate::ui::design::tokens::RADIUS_PILL;
use crate::ui::design::typography::{tabular_nums, MONO_FONT_FAMILY};
use crate::ui::model::{format_db, meter_db_to_height_pct};
use crate::ui::state::MixerView;

/// Identifies which signal in [`MeterStore`] feeds a live meter widget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum MeterSource {
    Channel(ChannelId),
    MonitorMaster,
    StreamMaster,
    CustomMix(MixId),
    Recording(RecordingSource),
}

struct TelemetryWake {
    service: Arc<MixerService>,
    window_hwnd: Rc<Cell<isize>>,
    ui_hidden: Rc<Cell<bool>>,
}

/// Shared reactive store holding the latest `MeterSnapshot`, Pro peak-hold/clip counters,
/// and current visual theme/accent tokens for all live meter & spectrum widgets.
pub(crate) struct MeterStore {
    pub snapshot: MeterSnapshot,
    pub channel_peak_hold: HashMap<ChannelId, f32>,
    pub channel_clips: HashMap<ChannelId, u32>,
    pub palette: Palette,
    pub master_spectrum_accent: Hsla,
    pub eq_spectrum_accent: Hsla,
    pub eco_mode: bool,
    telemetry_wake: Option<TelemetryWake>,
}

impl MeterStore {
    pub fn new(snapshot: MeterSnapshot, palette: Palette) -> Self {
        Self {
            snapshot,
            channel_peak_hold: HashMap::new(),
            channel_clips: HashMap::new(),
            master_spectrum_accent: palette.accent,
            eq_spectrum_accent: palette.accent,
            palette,
            eco_mode: false,
            telemetry_wake: None,
        }
    }

    pub fn set_eco_mode(&mut self, eco: bool) {
        self.eco_mode = eco;
    }

    pub fn attach_telemetry_wake(
        &mut self,
        service: Arc<MixerService>,
        window_hwnd: Rc<Cell<isize>>,
        ui_hidden: Rc<Cell<bool>>,
    ) {
        self.telemetry_wake = Some(TelemetryWake {
            service,
            window_hwnd,
            ui_hidden,
        });
    }

    /// Re-enables backend telemetry immediately on the first painted meter frame after tray/taskbar restore.
    pub fn wake_telemetry_if_visible(&self) {
        if let Some(wake) = &self.telemetry_wake {
            if wake.ui_hidden.get()
                && crate::ui::window_render_tier(wake.window_hwnd.get())
                    != crate::ui::WindowRenderTier::Hidden
            {
                wake.ui_hidden.set(false);
                wake.service.set_telemetry_power_mode(self.eco_mode, false);
            }
        }
    }

    pub fn update_snapshot(&mut self, snap: MeterSnapshot) {
        for ch in &snap.channels {
            let peak = ch.reading.peak_left_db.max(ch.reading.peak_right_db);
            let entry = self
                .channel_peak_hold
                .entry(ch.channel_id)
                .or_insert(MIN_GAIN_DB);
            if peak > *entry {
                *entry = peak;
            }
            if ch.reading.clipping {
                let cnt = self.channel_clips.entry(ch.channel_id).or_insert(0);
                *cnt = cnt.saturating_add(1);
            }
        }
        self.snapshot = snap;
    }

    pub fn clear_snapshot(&mut self) {
        self.snapshot = MeterSnapshot::default();
    }

    pub fn reset_channel_peak_hold(&mut self, id: ChannelId) {
        self.channel_peak_hold.insert(id, MIN_GAIN_DB);
        self.channel_clips.insert(id, 0);
    }

    pub fn sync_visuals(&mut self, palette: Palette, master_accent: Hsla, eq_accent: Hsla) -> bool {
        let changed = self.palette != palette
            || self.master_spectrum_accent != master_accent
            || self.eq_spectrum_accent != eq_accent;
        if changed {
            self.palette = palette;
            self.master_spectrum_accent = master_accent;
            self.eq_spectrum_accent = eq_accent;
        }
        changed
    }

    pub fn reading_for_channel(&self, id: ChannelId) -> MeterReading {
        self.snapshot
            .channels
            .iter()
            .find(|m| m.channel_id == id)
            .map(|m| m.reading)
            .unwrap_or_default()
    }

    pub fn reading_for_custom_mix(&self, id: MixId) -> MeterReading {
        self.snapshot
            .custom_mix_meters
            .iter()
            .find(|m| m.mix_id == id)
            .map(|m| m.reading)
            .unwrap_or_default()
    }

    pub fn reading_for(&self, source: MeterSource) -> MeterReading {
        match source {
            MeterSource::Channel(id) => self.reading_for_channel(id),
            MeterSource::MonitorMaster => self.snapshot.monitor_master,
            MeterSource::StreamMaster => self.snapshot.stream_master,
            MeterSource::CustomMix(id) => self.reading_for_custom_mix(id),
            MeterSource::Recording(rec_src) => match rec_src {
                RecordingSource::Monitor => self.snapshot.monitor_master,
                RecordingSource::Stream => self.snapshot.stream_master,
                RecordingSource::Both => {
                    let a = self.snapshot.monitor_master;
                    let b = self.snapshot.stream_master;
                    MeterReading {
                        peak_left_db: a.peak_left_db.max(b.peak_left_db),
                        peak_right_db: a.peak_right_db.max(b.peak_right_db),
                        rms_left_db: a.rms_left_db.max(b.rms_left_db),
                        rms_right_db: a.rms_right_db.max(b.rms_right_db),
                        clipping: a.clipping || b.clipping,
                        gate_open: a.gate_open || b.gate_open,
                        comp_gain_reduction_db: a
                            .comp_gain_reduction_db
                            .min(b.comp_gain_reduction_db),
                        agc_gain_db: if a.agc_gain_db.abs() >= b.agc_gain_db.abs() {
                            a.agc_gain_db
                        } else {
                            b.agc_gain_db
                        },
                        duck_gain_reduction_db: a
                            .duck_gain_reduction_db
                            .min(b.duck_gain_reduction_db),
                    }
                }
                RecordingSource::Custom { id } => self.reading_for_custom_mix(id),
            },
        }
    }

    pub fn peak_hold_and_clips(&self, id: ChannelId) -> (f32, u32) {
        let reading = self.reading_for_channel(id);
        let peak_hold = self
            .channel_peak_hold
            .get(&id)
            .copied()
            .unwrap_or(MIN_GAIN_DB)
            .max(reading.peak_left_db.max(reading.peak_right_db));
        let clips = self.channel_clips.get(&id).copied().unwrap_or(0);
        (peak_hold, clips)
    }

    pub fn spectrum(&self, selected_channel: bool) -> SpectrumData {
        if selected_channel {
            self.snapshot.selected_spectrum
        } else {
            self.snapshot.master_spectrum
        }
    }
}

/// Leaf view rendering a live 32-band logarithmic spectrum (dock, Matrix header, or EQ backdrop).
pub(crate) struct LiveSpectrumView {
    store: Entity<MeterStore>,
    selected_channel: bool,
    height_px: Option<f32>,
    compact: bool,
    eq_backdrop: bool,
}

impl LiveSpectrumView {
    pub fn new(
        store: Entity<MeterStore>,
        selected_channel: bool,
        height_px: Option<f32>,
        compact: bool,
        eq_backdrop: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            selected_channel,
            height_px,
            compact,
            eq_backdrop,
        }
    }
}

impl Render for LiveSpectrumView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        store.wake_telemetry_if_visible();
        let palette = store.palette;
        let compact = self.compact;
        let eq_backdrop = self.eq_backdrop;

        let el: gpui::AnyElement = if store.eco_mode {
            if eq_backdrop {
                div().size_full().into_any_element()
            } else {
                canvas(
                    |b, _, _| b,
                    move |b, _, window, _| {
                        paint_eco_spectrum_floor(b, &palette, false, window);
                    },
                )
                .size_full()
                .into_any_element()
            }
        } else {
            let data = store.spectrum(self.selected_channel);
            let accent = if self.selected_channel {
                store.eq_spectrum_accent
            } else {
                store.master_spectrum_accent
            };
            canvas(
                |b, _, _| b,
                move |b, _, window, _| {
                    paint_spectrum_bands(b, &data, accent, &palette, compact, eq_backdrop, window);
                },
            )
            .size_full()
            .into_any_element()
        };

        if let Some(h) = self.height_px {
            div().w_full().h(px(h)).child(el)
        } else {
            div().size_full().child(el)
        }
    }
}

/// Visual configuration synced from `MixerView` into [`LiveStudioSpectrumView`] without leases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StudioSpectrumCfg {
    pub selected_channel: bool,
    pub style: SpectrumStyle,
}

/// Full-size Studio Dock live 32-band FFT analyzer supporting `Bars`, `Curve`, and `Mirror`
/// styles and live `Master` vs `Selected Strip` signal switching without waking `MixerView`.
pub(crate) struct LiveStudioSpectrumView {
    store: Entity<MeterStore>,
    cfg: Rc<Cell<StudioSpectrumCfg>>,
}

impl LiveStudioSpectrumView {
    pub fn new(
        store: Entity<MeterStore>,
        cfg: Rc<Cell<StudioSpectrumCfg>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store, cfg }
    }
}

impl Render for LiveStudioSpectrumView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        store.wake_telemetry_if_visible();
        let palette = store.palette;
        let cfg = self.cfg.get();

        if store.eco_mode {
            return canvas(
                |b, _, _| b,
                move |b, _, window, _| {
                    paint_eco_spectrum_floor(b, &palette, false, window);
                },
            )
            .size_full()
            .into_any_element();
        }

        let data = store.spectrum(cfg.selected_channel);
        let accent = if cfg.selected_channel {
            store.eq_spectrum_accent
        } else {
            store.master_spectrum_accent
        };
        let style = cfg.style;
        canvas(
            |b, _, _| b,
            move |b, _, window, _| {
                paint_studio_spectrum(b, &data, style, accent, &palette, window);
            },
        )
        .size_full()
        .into_any_element()
    }
}

/// Leaf view rendering a live stereo vertical or horizontal level meter.
pub(crate) struct LiveMeterView {
    store: Entity<MeterStore>,
    source: Rc<Cell<MeterSource>>,
    vertical: bool,
}

impl LiveMeterView {
    pub fn new(
        store: Entity<MeterStore>,
        source: Rc<Cell<MeterSource>>,
        vertical: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            source,
            vertical,
        }
    }
}

impl Render for LiveMeterView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        store.wake_telemetry_if_visible();
        let reading = store.reading_for(self.source.get());
        let p = store.palette;
        if self.vertical {
            div().h_full().child(vertical_meter(reading, &p))
        } else {
            div().w_full().child(horizontal_meter(reading, &p))
        }
    }
}

/// Leaf view rendering the compressor gain-reduction bar + live `-X.X dB` readout for a channel.
pub(crate) struct LiveGrBarView {
    store: Entity<MeterStore>,
    channel_id: ChannelId,
}

impl LiveGrBarView {
    pub fn new(store: Entity<MeterStore>, channel_id: ChannelId, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store, channel_id }
    }
}

impl Render for LiveGrBarView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let p = store.palette;
        let reading = store.reading_for_channel(self.channel_id);
        div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .child(gr_bar(reading.comp_gain_reduction_db, &p)),
            )
            .child(
                div()
                    .w(px(58.0))
                    .text_right()
                    .text_size(px(11.0))
                    .font_family(MONO_FONT_FAMILY)
                    .font_features(tabular_nums())
                    .text_color(p.warn)
                    .child(format!("-{:.1} dB", reading.comp_gain_reduction_db.abs())),
            )
    }
}

/// Leaf view rendering the live Noise Gate `Open`/`Closed` status pill for a channel.
pub(crate) struct LiveGateBadgeView {
    store: Entity<MeterStore>,
    channel_id: ChannelId,
}

impl LiveGateBadgeView {
    pub fn new(store: Entity<MeterStore>, channel_id: ChannelId, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store, channel_id }
    }
}

impl Render for LiveGateBadgeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let p = store.palette;
        let open = store.reading_for_channel(self.channel_id).gate_open;
        div()
            .px(px(7.0))
            .h(px(20.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .rounded(px(RADIUS_PILL))
            .bg(p.bg_inset)
            .child(div().size(px(5.0)).rounded(px(RADIUS_PILL)).bg(if open {
                p.success
            } else {
                p.text_muted
            }))
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(if open { p.success } else { p.text_muted })
                    .child(if open { "Open" } else { "Closed" }),
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PeakBadgeVariant {
    VerticalCard,
    HorizontalCard,
}

/// Leaf view rendering the clickable Pro peak-hold / CLIP badge for a channel.
pub(crate) struct LivePeakBadgeView {
    store: Entity<MeterStore>,
    channel_id: ChannelId,
    variant: PeakBadgeVariant,
}

impl LivePeakBadgeView {
    pub fn new(
        store: Entity<MeterStore>,
        channel_id: ChannelId,
        variant: PeakBadgeVariant,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            channel_id,
            variant,
        }
    }
}

impl Render for LivePeakBadgeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let p = store.palette;
        let (peak_hold, clips) = store.peak_hold_and_clips(self.channel_id);
        let id = self.channel_id;
        let label = if clips > 0 {
            format!("CLIP {clips}")
        } else {
            format_db(peak_hold)
        };
        let text_col = if clips > 0 {
            p.danger
        } else if peak_hold > -6.0 {
            p.warn
        } else if self.variant == PeakBadgeVariant::HorizontalCard {
            p.text_secondary
        } else {
            p.text_muted
        };
        let store_handle = self.store.clone();
        let on_reset = move |_: &gpui::ClickEvent, _w: &mut Window, cx: &mut gpui::App| {
            store_handle.update(cx, |s, cx| {
                s.reset_channel_peak_hold(id);
                cx.notify();
            });
        };

        match self.variant {
            PeakBadgeVariant::VerticalCard => div()
                .id(ElementId::Name(format!("live-pk-v-{}", id.0).into()))
                .px(px(5.0))
                .h(px(20.0))
                .flex()
                .items_center()
                .rounded(px(5.0))
                .bg(if clips > 0 {
                    alpha(p.danger, 0.20)
                } else {
                    p.bg_inset
                })
                .text_size(px(10.0))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .text_color(text_col)
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(on_reset)
                .child(label),
            PeakBadgeVariant::HorizontalCard => div()
                .id(ElementId::Name(format!("live-pk-h-{}", id.0).into()))
                .w(px(68.0))
                .flex_none()
                .h(px(24.0))
                .px(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .whitespace_nowrap()
                .rounded(px(RADIUS_PILL))
                .bg(if clips > 0 {
                    alpha(p.danger, 0.20)
                } else {
                    p.bg_inset
                })
                .border_1()
                .border_color(if clips > 0 {
                    alpha(p.danger, 0.45)
                } else {
                    p.border_subtle
                })
                .text_size(px(10.5))
                .font_family(MONO_FONT_FAMILY)
                .font_features(tabular_nums())
                .text_color(text_col)
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(on_reset)
                .child(label),
        }
    }
}

/// Visual state synced from `MixerView` into a cached [`LiveCapsuleView`] without entity leases.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CapsuleVisual {
    pub source: Option<MeterSource>,
    pub ratio: f32,
    pub dimmed: bool,
    pub compact: bool,
}

/// Leaf view painting a Wave Link-style capsule fader canvas directly from [`MeterStore`].
pub(crate) struct LiveCapsuleView {
    store: Entity<MeterStore>,
    visual: Rc<Cell<CapsuleVisual>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl LiveCapsuleView {
    pub fn new(
        store: Entity<MeterStore>,
        visual: Rc<Cell<CapsuleVisual>>,
        bounds: Rc<Cell<Bounds<Pixels>>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self {
            store,
            visual,
            bounds,
        }
    }
}

impl Render for LiveCapsuleView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        store.wake_telemetry_if_visible();
        let p = store.palette;
        let vis = self.visual.get();
        let meter = vis.source.map(|src| {
            let m = store.reading_for(src);
            (
                meter_db_to_height_pct(m.rms_left_db.max(m.rms_right_db)),
                meter_db_to_height_pct(m.peak_left_db.max(m.peak_right_db)),
            )
        });
        let (track_h, thumb_sz, inset) = if vis.compact {
            (COMPACT_TRACK_H, COMPACT_THUMB, COMPACT_INSET)
        } else {
            (TRACK_H, THUMB, INSET)
        };
        let b_paint = self.bounds.clone();
        canvas(
            move |b, _, _| b_paint.set(b),
            move |b, _, window, _| {
                paint_capsule(
                    b, vis.ratio, meter, vis.dimmed, track_h, thumb_sz, inset, &p, window,
                );
            },
        )
        .size_full()
    }
}

/// Recorder page live meter + optional Pro Peak/RMS/Headroom readout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RecorderMeterCfg {
    pub source: RecordingSource,
    pub pro: bool,
}

pub(crate) struct LiveRecorderMeterView {
    store: Entity<MeterStore>,
    cfg: Rc<Cell<RecorderMeterCfg>>,
}

impl LiveRecorderMeterView {
    pub fn new(
        store: Entity<MeterStore>,
        cfg: Rc<Cell<RecorderMeterCfg>>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        Self { store, cfg }
    }
}

impl Render for LiveRecorderMeterView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        store.wake_telemetry_if_visible();
        let p = store.palette;
        let cfg = self.cfg.get();
        let meter = store.reading_for(MeterSource::Recording(cfg.source));
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(horizontal_meter(meter, &p))
            .when(cfg.pro, |d| {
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
            })
    }
}

/// Stable cache keys for live meter widgets owned by `MixerView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum MeterKey {
    ChannelVertical(ChannelId),
    ChannelHorizontal(ChannelId),
    ChannelMini(ChannelId),
    DockBus(OutputBus),
    DockCustomMix(MixId),
    RackBus(OutputBus),
    RackCustomMix(MixId),
    MiniMaster,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CapsuleKey {
    ChannelMaster(ChannelId),
    ChannelCell(ChannelId, MixColumnId),
    MixHeader(MixColumnId),
}

struct CachedMeter {
    entity: Entity<LiveMeterView>,
    source: Rc<Cell<MeterSource>>,
}

struct CachedCapsule {
    entity: Entity<LiveCapsuleView>,
    visual: Rc<Cell<CapsuleVisual>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

/// Persistent cache of leaf meter/spectrum entities so `MixerView::render` never allocates
/// new GPUI entities on re-render and meter ticks never wake `MixerView`.
pub(crate) struct MeterViewCache {
    pub store: Entity<MeterStore>,
    pub master_spectrum_dock: Entity<LiveSpectrumView>,
    pub master_spectrum_matrix: Entity<LiveSpectrumView>,
    pub eq_spectrum_backdrop: Entity<LiveSpectrumView>,
    studio_spectrum: Entity<LiveStudioSpectrumView>,
    studio_spectrum_cfg: Rc<Cell<StudioSpectrumCfg>>,
    recorder_meter: Entity<LiveRecorderMeterView>,
    recorder_cfg: Rc<Cell<RecorderMeterCfg>>,
    meters: RefCell<HashMap<MeterKey, CachedMeter>>,
    capsules: RefCell<HashMap<CapsuleKey, CachedCapsule>>,
    peak_badges: RefCell<HashMap<(ChannelId, PeakBadgeVariant), Entity<LivePeakBadgeView>>>,
    gr_bars: RefCell<HashMap<ChannelId, Entity<LiveGrBarView>>>,
    gate_badges: RefCell<HashMap<ChannelId, Entity<LiveGateBadgeView>>>,
}

impl MeterViewCache {
    pub fn new(store: Entity<MeterStore>, cx: &mut Context<MixerView>) -> Self {
        let master_spectrum_dock =
            cx.new(|cx| LiveSpectrumView::new(store.clone(), false, Some(34.0), true, false, cx));
        let master_spectrum_matrix =
            cx.new(|cx| LiveSpectrumView::new(store.clone(), false, Some(24.0), true, false, cx));
        let eq_spectrum_backdrop =
            cx.new(|cx| LiveSpectrumView::new(store.clone(), true, None, false, true, cx));
        let studio_spectrum_cfg = Rc::new(Cell::new(StudioSpectrumCfg {
            selected_channel: false,
            style: SpectrumStyle::Bars,
        }));
        let studio_spectrum = cx
            .new(|cx| LiveStudioSpectrumView::new(store.clone(), studio_spectrum_cfg.clone(), cx));
        let recorder_cfg = Rc::new(Cell::new(RecorderMeterCfg {
            source: RecordingSource::Stream,
            pro: false,
        }));
        let recorder_meter =
            cx.new(|cx| LiveRecorderMeterView::new(store.clone(), recorder_cfg.clone(), cx));
        Self {
            store,
            master_spectrum_dock,
            master_spectrum_matrix,
            eq_spectrum_backdrop,
            studio_spectrum,
            studio_spectrum_cfg,
            recorder_meter,
            recorder_cfg,
            meters: RefCell::new(HashMap::new()),
            capsules: RefCell::new(HashMap::new()),
            peak_badges: RefCell::new(HashMap::new()),
            gr_bars: RefCell::new(HashMap::new()),
            gate_badges: RefCell::new(HashMap::new()),
        }
    }

    pub fn live_meter(
        &self,
        key: MeterKey,
        source: MeterSource,
        vertical: bool,
        cx: &mut Context<MixerView>,
    ) -> Entity<LiveMeterView> {
        let mut map = self.meters.borrow_mut();
        if let Some(entry) = map.get(&key) {
            entry.source.set(source);
            return entry.entity.clone();
        }
        let cell = Rc::new(Cell::new(source));
        let store = self.store.clone();
        let entity = cx.new(|cx| LiveMeterView::new(store, cell.clone(), vertical, cx));
        map.insert(
            key,
            CachedMeter {
                entity: entity.clone(),
                source: cell,
            },
        );
        entity
    }

    pub fn live_gr_bar(
        &self,
        channel_id: ChannelId,
        cx: &mut Context<MixerView>,
    ) -> Entity<LiveGrBarView> {
        let mut map = self.gr_bars.borrow_mut();
        if let Some(ent) = map.get(&channel_id) {
            return ent.clone();
        }
        let store = self.store.clone();
        let ent = cx.new(|cx| LiveGrBarView::new(store, channel_id, cx));
        map.insert(channel_id, ent.clone());
        ent
    }

    pub fn live_gate_badge(
        &self,
        channel_id: ChannelId,
        cx: &mut Context<MixerView>,
    ) -> Entity<LiveGateBadgeView> {
        let mut map = self.gate_badges.borrow_mut();
        if let Some(ent) = map.get(&channel_id) {
            return ent.clone();
        }
        let store = self.store.clone();
        let ent = cx.new(|cx| LiveGateBadgeView::new(store, channel_id, cx));
        map.insert(channel_id, ent.clone());
        ent
    }

    pub fn live_peak_badge(
        &self,
        channel_id: ChannelId,
        variant: PeakBadgeVariant,
        cx: &mut Context<MixerView>,
    ) -> Entity<LivePeakBadgeView> {
        let mut map = self.peak_badges.borrow_mut();
        let key = (channel_id, variant);
        if let Some(ent) = map.get(&key) {
            return ent.clone();
        }
        let store = self.store.clone();
        let ent = cx.new(|cx| LivePeakBadgeView::new(store, channel_id, variant, cx));
        map.insert(key, ent.clone());
        ent
    }

    pub fn live_studio_spectrum(
        &self,
        selected_channel: bool,
        style: SpectrumStyle,
    ) -> Entity<LiveStudioSpectrumView> {
        self.studio_spectrum_cfg.set(StudioSpectrumCfg {
            selected_channel,
            style,
        });
        self.studio_spectrum.clone()
    }

    pub fn live_recorder_meter(
        &self,
        source: RecordingSource,
        pro: bool,
    ) -> Entity<LiveRecorderMeterView> {
        self.recorder_cfg.set(RecorderMeterCfg { source, pro });
        self.recorder_meter.clone()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn live_capsule_fader(
        &self,
        key: CapsuleKey,
        id: impl Into<ElementId>,
        ratio: f32,
        source: Option<MeterSource>,
        dimmed: bool,
        compact: bool,
        cx: &mut Context<MixerView>,
        on_input: impl Fn(&mut MixerView, SliderInput, &mut Context<MixerView>) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let ratio = if ratio.is_finite() {
            ratio.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let vis = CapsuleVisual {
            source,
            ratio,
            dimmed,
            compact,
        };
        let (entity, bounds) = {
            let mut map = self.capsules.borrow_mut();
            if let Some(entry) = map.get(&key) {
                entry.visual.set(vis);
                (entry.entity.clone(), entry.bounds.clone())
            } else {
                let visual_cell = Rc::new(Cell::new(vis));
                let bounds_cell = Rc::new(Cell::new(Bounds::<Pixels>::default()));
                let store = self.store.clone();
                let entity = cx.new(|cx| {
                    LiveCapsuleView::new(store, visual_cell.clone(), bounds_cell.clone(), cx)
                });
                map.insert(
                    key,
                    CachedCapsule {
                        entity: entity.clone(),
                        visual: visual_cell,
                        bounds: bounds_cell.clone(),
                    },
                );
                (entity, bounds_cell)
            }
        };

        let thumb_sz = if compact { COMPACT_THUMB } else { THUMB };
        let handler: SliderHandler = Rc::new(on_input);
        let el = div()
            .id(id)
            .flex_1()
            .min_w(px(60.0))
            .h(px(thumb_sz))
            .cursor_pointer()
            .child(entity);

        slider_gestures(
            el,
            handler,
            bounds,
            move |b, pos| {
                Some(crate::ui::components::capsule_fader::ratio_at_with(
                    b,
                    f32::from(pos.x),
                    thumb_sz,
                ))
            },
            cx,
        )
    }

    /// Drops cached entities for channels or custom mixes that no longer exist.
    pub fn prune(&self, state: &MixerState) {
        let ch_ids: HashSet<ChannelId> = state.channels.iter().map(|c| c.id).collect();
        let mix_ids: HashSet<MixId> = state.custom_mixes.iter().map(|m| m.id).collect();

        self.meters.borrow_mut().retain(|k, _| match k {
            MeterKey::ChannelVertical(id)
            | MeterKey::ChannelHorizontal(id)
            | MeterKey::ChannelMini(id) => ch_ids.contains(id),
            MeterKey::DockCustomMix(id) | MeterKey::RackCustomMix(id) => mix_ids.contains(id),
            MeterKey::DockBus(_) | MeterKey::RackBus(_) | MeterKey::MiniMaster => true,
        });
        self.capsules.borrow_mut().retain(|k, _| match k {
            CapsuleKey::ChannelMaster(id) => ch_ids.contains(id),
            CapsuleKey::ChannelCell(ch_id, col) => {
                ch_ids.contains(ch_id)
                    && match col {
                        MixColumnId::Custom { id } => mix_ids.contains(id),
                        MixColumnId::Monitor | MixColumnId::Stream => true,
                    }
            }
            CapsuleKey::MixHeader(col) => match col {
                MixColumnId::Custom { id } => mix_ids.contains(id),
                MixColumnId::Monitor | MixColumnId::Stream => true,
            },
        });
        self.peak_badges
            .borrow_mut()
            .retain(|(id, _), _| ch_ids.contains(id));
        self.gr_bars
            .borrow_mut()
            .retain(|id, _| ch_ids.contains(id));
        self.gate_badges
            .borrow_mut()
            .retain(|id, _| ch_ids.contains(id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::settings::ThemeId;

    #[test]
    fn meter_store_eco_mode_defaults_false_and_toggles() {
        let mut store = MeterStore::new(
            MeterSnapshot::default(),
            Palette::for_theme(ThemeId::ObsidianPro),
        );
        assert!(!store.eco_mode);
        store.set_eco_mode(true);
        assert!(store.eco_mode);
        store.set_eco_mode(false);
        assert!(!store.eco_mode);
    }
}
