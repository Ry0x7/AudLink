//! Wave Link 3.0-style capsule fader: a 16px matte track with the channel's live post-fader
//! meter painted inside, a unity tick at 0 dB, and a calm matte thumb. Click/drag, Shift + Scroll
//! fine-adjust, and double-click reset share [`slider_gestures`]; repaints are event-driven.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    bounds, canvas, div, point, prelude::*, px, quad, size, BorderStyle, Bounds, Context, Corners,
    Div, Edges, ElementId, Hsla, Pixels, Stateful, Window,
};

use crate::domain::models::MeterReading;
use crate::ui::components::controls::{slider_gestures, SliderHandler, SliderInput};
use crate::ui::components::meter_bar::zone_color;
use crate::ui::design::theme::{alpha, mix, Palette};
use crate::ui::model::{gain_db_to_ratio, meter_db_to_height_pct};
use crate::ui::state::MixerView;

pub(crate) const TRACK_H: f32 = 16.0;
pub(crate) const THUMB: f32 = 18.0;
/// Meter inset inside the capsule so the fill reads as "inside" the track.
pub(crate) const INSET: f32 = 3.0;

pub(crate) const COMPACT_TRACK_H: f32 = 12.0;
pub(crate) const COMPACT_THUMB: f32 = 14.0;
pub(crate) const COMPACT_INSET: f32 = 2.0;

/// Thumb-center travel `(start_x, length)`: the thumb never overhangs the capsule ends.
fn travel_with(b: Bounds<Pixels>, thumb: f32) -> (f32, f32) {
    let start = f32::from(b.origin.x) + thumb / 2.0;
    (start, (f32::from(b.size.width) - thumb).max(1.0))
}

#[cfg(test)]
fn travel(b: Bounds<Pixels>) -> (f32, f32) {
    travel_with(b, THUMB)
}

/// Pointer x -> fader travel `[0, 1]`; the exact inverse of the painted thumb position.
pub(crate) fn ratio_at_with(b: Bounds<Pixels>, x: f32, thumb: f32) -> f32 {
    let (start, len) = travel_with(b, thumb);
    ((x - start) / len).clamp(0.0, 1.0)
}

#[cfg(test)]
pub(crate) fn ratio_at(b: Bounds<Pixels>, x: f32) -> f32 {
    ratio_at_with(b, x, THUMB)
}

fn fill(window: &mut Window, r: Bounds<Pixels>, radius: f32, color: Hsla) {
    window.paint_quad(quad(
        r,
        Corners::all(px(radius)),
        color,
        Edges::default(),
        Hsla::transparent_black(),
        BorderStyle::Solid,
    ));
}

/// `meter` is `(rms, peak)` normalized to `[0, 1]`; it is scaled by fader travel so the
/// post-fader level never runs past the thumb.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_capsule(
    b: Bounds<Pixels>,
    ratio: f32,
    meter: Option<(f32, f32)>,
    dimmed: bool,
    track_h: f32,
    thumb_sz: f32,
    inset: f32,
    p: &Palette,
    window: &mut Window,
) {
    let ox = f32::from(b.origin.x);
    let w = f32::from(b.size.width);
    let cy = f32::from(b.origin.y) + f32::from(b.size.height) / 2.0;
    let rect = |x: f32, y: f32, w: f32, h: f32| bounds(point(px(x), px(y)), size(px(w), px(h)));
    let (start, len) = travel_with(b, thumb_sz);
    let thumb_x = start + ratio * len;

    let track_bg = if p.is_dark { p.bg_elevated } else { p.bg_inset };
    let track_border = if p.is_dark {
        Hsla::transparent_black()
    } else {
        p.border_default
    };
    window.paint_quad(quad(
        rect(ox, cy - track_h / 2.0, w, track_h),
        Corners::all(px(track_h / 2.0)),
        track_bg,
        if p.is_dark {
            Edges::default()
        } else {
            Edges::all(px(1.0))
        },
        track_border,
        BorderStyle::Solid,
    ));
    // Quiet volume wash up to the thumb keeps the setting readable when the source is silent.
    let wash = alpha(
        p.text_primary,
        if dimmed {
            0.05
        } else if p.is_dark {
            0.08
        } else {
            0.13
        },
    );
    fill(
        window,
        rect(ox, cy - track_h / 2.0, thumb_x - ox, track_h),
        track_h / 2.0,
        wash,
    );

    let inner_h = track_h - 2.0 * inset;
    let span = (thumb_x - ox - inset).max(0.0);
    if let Some((rms, peak)) = meter.filter(|_| !dimmed) {
        let level_w = rms * span;
        if level_w > 0.5 {
            let color = alpha(zone_color(rms, p), 0.92);
            fill(
                window,
                rect(
                    ox + inset,
                    cy - inner_h / 2.0,
                    level_w.max(inner_h),
                    inner_h,
                ),
                inner_h / 2.0,
                color,
            );
        }
        if peak > 0.01 {
            let x = ox + inset + peak * span;
            fill(
                window,
                rect(x - 1.0, cy - inner_h / 2.0, 2.0, inner_h),
                1.0,
                zone_color(peak, p),
            );
        }
    }

    // Unity (0 dB) tick.
    let unity_x = start + gain_db_to_ratio(0.0) * len;
    let tick_h = (track_h - 6.0).max(4.0);
    fill(
        window,
        rect(unity_x - 1.0, cy - tick_h / 2.0, 2.0, tick_h),
        1.0,
        alpha(p.text_primary, if p.is_dark { 0.45 } else { 0.55 }),
    );

    let thumb = if p.is_dark {
        mix(
            p.bg_elevated,
            p.text_primary,
            if dimmed { 0.35 } else { 0.62 },
        )
    } else {
        mix(
            p.bg_surface,
            p.text_primary,
            if dimmed { 0.45 } else { 0.80 },
        )
    };
    fill(
        window,
        rect(
            thumb_x - thumb_sz / 2.0,
            cy - thumb_sz / 2.0,
            thumb_sz,
            thumb_sz,
        ),
        thumb_sz / 2.0,
        thumb,
    );
}

#[allow(clippy::too_many_arguments)]
fn capsule_fader_sized(
    id: impl Into<ElementId>,
    ratio: f32,
    reading: Option<&MeterReading>,
    dimmed: bool,
    track_h: f32,
    thumb_sz: f32,
    inset: f32,
    p: &Palette,
    cx: &mut Context<MixerView>,
    on_input: impl Fn(&mut MixerView, SliderInput, &mut Context<MixerView>) + 'static,
) -> Stateful<Div> {
    let ratio = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let meter = reading.map(|m| {
        (
            meter_db_to_height_pct(m.rms_left_db.max(m.rms_right_db)),
            meter_db_to_height_pct(m.peak_left_db.max(m.peak_right_db)),
        )
    });
    let handler: SliderHandler = Rc::new(on_input);
    let track = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let (b_paint, pal) = (track.clone(), *p);

    let el = div()
        .id(id)
        .flex_1()
        .min_w(px(60.0))
        .h(px(thumb_sz))
        .cursor_pointer()
        .child(
            canvas(
                move |b, _, _| b_paint.set(b),
                move |b, _, window, _| {
                    paint_capsule(
                        b, ratio, meter, dimmed, track_h, thumb_sz, inset, &pal, window,
                    )
                },
            )
            .size_full(),
        );
    slider_gestures(
        el,
        handler,
        track,
        move |b, pos| Some(ratio_at_with(b, f32::from(pos.x), thumb_sz)),
        cx,
    )
}

/// Horizontal capsule fader filling its parent's width. `reading` drives the in-track meter;
/// `dimmed` (muted/unrouted) hides it and softens the thumb.
pub fn capsule_fader(
    id: impl Into<ElementId>,
    ratio: f32,
    reading: Option<&MeterReading>,
    dimmed: bool,
    p: &Palette,
    cx: &mut Context<MixerView>,
    on_input: impl Fn(&mut MixerView, SliderInput, &mut Context<MixerView>) + 'static,
) -> Stateful<Div> {
    capsule_fader_sized(
        id, ratio, reading, dimmed, TRACK_H, THUMB, INSET, p, cx, on_input,
    )
}

/// Compact horizontal capsule fader (12px track / 14px thumb) for Mix column master headers.
pub fn compact_capsule_fader(
    id: impl Into<ElementId>,
    ratio: f32,
    reading: Option<&MeterReading>,
    dimmed: bool,
    p: &Palette,
    cx: &mut Context<MixerView>,
    on_input: impl Fn(&mut MixerView, SliderInput, &mut Context<MixerView>) + 'static,
) -> Stateful<Div> {
    capsule_fader_sized(
        id,
        ratio,
        reading,
        dimmed,
        COMPACT_TRACK_H,
        COMPACT_THUMB,
        COMPACT_INSET,
        p,
        cx,
        on_input,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_mapping_inverts_thumb_travel_and_clamps_at_the_caps() {
        let b = bounds(point(px(100.0), px(0.0)), size(px(218.0), px(THUMB)));
        let (start, len) = travel(b);
        assert_eq!((start, len), (109.0, 200.0));
        for r in [0.0, 0.25, gain_db_to_ratio(0.0), 1.0] {
            assert!((ratio_at(b, start + r * len) - r).abs() < 1e-5, "{r}");
        }
        assert_eq!(ratio_at(b, 0.0), 0.0);
        assert_eq!(ratio_at(b, 1_000.0), 1.0);
    }
}
