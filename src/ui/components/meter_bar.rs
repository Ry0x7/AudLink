//! Anti-aliased sub-pixel `gpui::canvas` stereo level meters (smooth gradient RMS body +
//! ballistic peak-hold tick) and the compressor gain-reduction bar.

use gpui::{
    bounds, canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, quad, relative,
    size, BorderStyle, Bounds, Corners, Div, Edges, Hsla, Pixels, Window,
};

use crate::domain::models::MeterReading;
use crate::ui::design::theme::{alpha, Palette};
use crate::ui::design::tokens::RADIUS_PILL;
use crate::ui::model::meter_db_to_height_pct;

/// `-12 dBFS` normalized threshold (mint -> amber).
const AMBER_STOP: f32 = 0.80;
/// `-3 dBFS` normalized threshold (amber -> red).
const RED_STOP: f32 = 0.95;

/// Zone color for a normalized meter level: mint (nominal) -> amber (-12 dB) -> red (-3 dB).
pub(crate) fn zone_color(level: f32, p: &Palette) -> Hsla {
    if level >= RED_STOP {
        p.danger
    } else if level >= AMBER_STOP {
        p.warn
    } else {
        p.success
    }
}

/// Linearly blends two `Hsla` colors along `t` in `[0.0, 1.0]` (shortest hue arc).
fn lerp_hsla(a: Hsla, b: Hsla, t: f32) -> Hsla {
    if t <= 0.0 {
        return a;
    }
    if t >= 1.0 {
        return b;
    }
    let mut dh = b.h - a.h;
    if dh > 0.5 {
        dh -= 1.0;
    } else if dh < -0.5 {
        dh += 1.0;
    }
    Hsla {
        h: (a.h + dh * t).rem_euclid(1.0),
        s: a.s + (b.s - a.s) * t,
        l: a.l + (b.l - a.l) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

/// Paints a single anti-aliased gradient meter bar (`0.0..=1.0`) with subtle rounded caps and
/// a crisp floating peak-hold tick directly onto GPUI's GPU quad batch.
fn paint_bar(
    rect: Bounds<Pixels>,
    peak_db: f32,
    rms_db: f32,
    vertical: bool,
    p: &Palette,
    window: &mut Window,
) {
    let ox = f32::from(rect.origin.x);
    let oy = f32::from(rect.origin.y);
    let w = f32::from(rect.size.width).max(1.0);
    let h = f32::from(rect.size.height).max(1.0);
    let thickness = if vertical { w } else { h };
    let length = if vertical { h } else { w };
    let cap_r = (thickness * 0.5).clamp(1.0, 3.0);

    // Inset track capsule with a subtle hairline rim so idle stereo channels stay crisp inside dark wells
    window.paint_quad(quad(
        rect,
        Corners::all(px(cap_r)),
        p.bg_canvas,
        Edges::all(px(0.5)),
        p.border_subtle,
        BorderStyle::Solid,
    ));

    let peak = meter_db_to_height_pct(peak_db);
    let level = meter_db_to_height_pct(rms_db).min(peak.max(0.0));

    // Continuous 3-zone smooth gradient: mint (0..0.80) -> amber (0.80..0.95) -> red (0.95..1.0)
    if level > 0.003 {
        let zones: [(f32, f32, Hsla, Hsla); 3] = [
            (0.0, AMBER_STOP, alpha(p.success, 0.78), p.success),
            (AMBER_STOP, RED_STOP, p.success, p.warn),
            (RED_STOP, 1.0, p.warn, p.danger),
        ];
        let angle = if vertical { 0.0 } else { 90.0 };

        for &(z0, z1, c0, c1) in &zones {
            if level <= z0 {
                break;
            }
            let end = level.min(z1);
            let frac = ((end - z0) / (z1 - z0)).clamp(0.0, 1.0);
            let end_color = lerp_hsla(c0, c1, frac);
            let is_start = z0 == 0.0;
            let is_tip = end >= level - 1e-5;

            let seg_start = z0 * length;
            let seg_len = ((end - z0) * length).max(0.75);
            let seg_bounds = if vertical {
                bounds(
                    point(px(ox), px(oy + length - seg_start - seg_len)),
                    size(px(w), px(seg_len)),
                )
            } else {
                bounds(point(px(ox + seg_start), px(oy)), size(px(seg_len), px(h)))
            };

            let corners = if vertical {
                Corners {
                    top_left: px(if is_tip { cap_r } else { 0.0 }),
                    top_right: px(if is_tip { cap_r } else { 0.0 }),
                    bottom_left: px(if is_start { cap_r } else { 0.0 }),
                    bottom_right: px(if is_start { cap_r } else { 0.0 }),
                }
            } else {
                Corners {
                    top_left: px(if is_start { cap_r } else { 0.0 }),
                    bottom_left: px(if is_start { cap_r } else { 0.0 }),
                    top_right: px(if is_tip { cap_r } else { 0.0 }),
                    bottom_right: px(if is_tip { cap_r } else { 0.0 }),
                }
            };

            let grad = linear_gradient(
                angle,
                linear_color_stop(c0, 0.0),
                linear_color_stop(end_color, 1.0),
            );
            window.paint_quad(quad(
                seg_bounds,
                corners,
                grad,
                Edges::default(),
                Hsla::transparent_black(),
                BorderStyle::Solid,
            ));
        }
    }

    // Crisp floating peak-hold tick (driven by ballistic StereoMeter peak falloff)
    if peak > 0.008 {
        let tick = 2.0_f32;
        let tick_bounds = if vertical {
            let py = (oy + length - peak * length - tick * 0.5).clamp(oy, oy + length - tick);
            bounds(point(px(ox), px(py)), size(px(w), px(tick)))
        } else {
            let px_pos = (ox + peak * length - tick * 0.5).clamp(ox, ox + length - tick);
            bounds(point(px(px_pos), px(oy)), size(px(tick), px(h)))
        };
        window.paint_quad(quad(
            tick_bounds,
            Corners::all(px(1.0)),
            zone_color(peak, p),
            Edges::default(),
            Hsla::transparent_black(),
            BorderStyle::Solid,
        ));
    }
}

/// Vertical L/R anti-aliased canvas meter that stretches to its parent's height, with clip LED on top.
pub fn vertical_meter(reading: MeterReading, p: &Palette) -> Div {
    let palette = *p;
    div()
        .h_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.0))
        .child(
            div()
                .size(px(4.5))
                .rounded(px(RADIUS_PILL))
                .bg(if reading.clipping {
                    p.danger
                } else {
                    p.bg_inset
                }),
        )
        .child(
            div().flex_1().min_h(px(0.0)).w(px(11.0)).child(
                canvas(
                    |b, _, _| b,
                    move |b, _, window, _| {
                        let ox = f32::from(b.origin.x);
                        let oy = f32::from(b.origin.y);
                        let w = f32::from(b.size.width).max(3.0);
                        let h = f32::from(b.size.height).max(1.0);
                        let gap = 2.0_f32;
                        let bar_w = ((w - gap) * 0.5).max(1.5);
                        let left = bounds(point(px(ox), px(oy)), size(px(bar_w), px(h)));
                        let right =
                            bounds(point(px(ox + bar_w + gap), px(oy)), size(px(bar_w), px(h)));
                        paint_bar(
                            left,
                            reading.peak_left_db,
                            reading.rms_left_db,
                            true,
                            &palette,
                            window,
                        );
                        paint_bar(
                            right,
                            reading.peak_right_db,
                            reading.rms_right_db,
                            true,
                            &palette,
                            window,
                        );
                    },
                )
                .size_full(),
            ),
        )
}

/// Horizontal L/R anti-aliased canvas meter that stretches to its parent's width (master buses & cards).
pub fn horizontal_meter(reading: MeterReading, p: &Palette) -> Div {
    let palette = *p;
    div().w_full().h(px(10.0)).child(
        canvas(
            |b, _, _| b,
            move |b, _, window, _| {
                let ox = f32::from(b.origin.x);
                let oy = f32::from(b.origin.y);
                let w = f32::from(b.size.width).max(1.0);
                let h = f32::from(b.size.height).max(3.0);
                let gap = 2.0_f32;
                let bar_h = ((h - gap) * 0.5).max(1.5);
                let top = bounds(point(px(ox), px(oy)), size(px(w), px(bar_h)));
                let bot = bounds(point(px(ox), px(oy + bar_h + gap)), size(px(w), px(bar_h)));
                paint_bar(
                    top,
                    reading.peak_left_db,
                    reading.rms_left_db,
                    false,
                    &palette,
                    window,
                );
                paint_bar(
                    bot,
                    reading.peak_right_db,
                    reading.rms_right_db,
                    false,
                    &palette,
                    window,
                );
            },
        )
        .size_full(),
    )
}

/// Compressor gain reduction (0–20 dB) drawn right-to-left in amber.
pub fn gr_bar(gr_db: f32, p: &Palette) -> Div {
    let gr = if gr_db.is_finite() {
        (gr_db.abs() / 20.0).clamp(0.0, 1.0)
    } else {
        0.0
    };
    div()
        .relative()
        .w_full()
        .h(px(4.0))
        .overflow_hidden()
        .rounded(px(RADIUS_PILL))
        .bg(p.bg_inset)
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(relative(gr))
                .rounded(px(RADIUS_PILL))
                .bg(p.warn),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::settings::ThemeId;

    #[test]
    fn zone_colors_and_gradient_lerp_match_meter_thresholds() {
        let p = Palette::for_theme(ThemeId::ObsidianPro);
        assert_eq!(zone_color(0.0, &p), p.success);
        assert_eq!(zone_color(0.79, &p), p.success);
        assert_eq!(zone_color(0.80, &p), p.warn);
        assert_eq!(zone_color(0.94, &p), p.warn);
        assert_eq!(zone_color(0.95, &p), p.danger);

        assert_eq!(lerp_hsla(p.success, p.warn, 0.0), p.success);
        assert_eq!(lerp_hsla(p.success, p.warn, 1.0), p.warn);
        let mid = lerp_hsla(p.success, p.warn, 0.5);
        assert!((mid.l - (p.success.l + p.warn.l) * 0.5).abs() < 1e-5);
    }
}
