//! Real-time 32-band logarithmic FFT spectrum visualizer (`20 Hz` – `20 kHz`, `-72 dBFS` .. `0 dBFS`).
//!
//! Purely event-driven: paints strictly from `MeterSnapshot::master_spectrum` or
//! `MeterSnapshot::selected_spectrum` with zero timers or animation loops, pixel-snapped
//! bar geometry (no sub-pixel shimmer), and smooth ballistic peak-hold ticks.

use gpui::{
    bounds, canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, quad,
    size, BorderStyle, Bounds, Corners, Div, Edges, Hsla, PathBuilder, Pixels, Point, Window,
};

use crate::domain::models::{SpectrumData, SPECTRUM_BANDS, SPECTRUM_FLOOR_DB};
use crate::system::settings::SpectrumStyle;
use crate::ui::design::theme::{alpha, Palette};

/// Maps a spectrum band magnitude in `[SPECTRUM_FLOOR_DB (-72), 0.0]` dBFS to `[0.0, 1.0]`.
#[inline]
pub fn spectrum_db_to_ratio(db: f32) -> f32 {
    if !db.is_finite() || db <= SPECTRUM_FLOOR_DB {
        return 0.0;
    }
    ((db - SPECTRUM_FLOOR_DB) / (0.0 - SPECTRUM_FLOOR_DB)).clamp(0.0, 1.0)
}

/// Computes crisp, centered, pixel-snapped `(start_x, bar_w, step)` for `bands` bars inside
/// `[ox, ox + w]` so compact RTA boxes never shimmer across fractional pixel boundaries.
#[inline]
pub(crate) fn snapped_spectrum_layout(ox: f32, w: f32, gap: f32, bands: usize) -> (f32, f32, f32) {
    let n = bands.max(1) as f32;
    let total_gap = gap * (n - 1.0);
    let raw_bar_w = ((w - total_gap) / n).max(1.0);
    // Snap bar width to 0.5px increments (1px on compact narrow boxes) to stop bar-width jitter.
    let bar_w = if raw_bar_w < 4.5 {
        raw_bar_w.floor().max(1.5)
    } else {
        (raw_bar_w * 2.0).floor() * 0.5
    };
    let step = bar_w + gap;
    let used_w = bar_w * n + total_gap;
    let start_x = (ox + ((w - used_w) * 0.5).max(0.0)).round();
    (start_x, bar_w, step)
}

/// Calm, single-quad studio baseline rendered when Low-Resource Eco Mode is active
/// (skips 64+ per-frame FFT gradient/peak quads on older integrated GPUs).
pub fn paint_eco_spectrum_floor(
    b: Bounds<Pixels>,
    p: &Palette,
    eq_backdrop: bool,
    window: &mut Window,
) {
    if eq_backdrop {
        return;
    }
    let w = f32::from(b.size.width).max(1.0);
    let h = f32::from(b.size.height).max(1.0);
    let ox = f32::from(b.origin.x);
    let oy = f32::from(b.origin.y);
    let bar_h = 2.0_f32.min(h);
    window.paint_quad(fill(
        bounds(
            point(px(ox), px((oy + h - bar_h).round())),
            size(px(w), px(bar_h)),
        ),
        p.border_subtle,
    ));
}

/// Paints 32 log-spaced gradient spectrum bars with rounded top caps and crisp peak-hold ticks.
///
/// When `eq_backdrop` is `true`, uses subtle translucency so the 8-band EQ curve and band
/// handles read cleanly over the live spectrum.
pub fn paint_spectrum_bands(
    b: Bounds<Pixels>,
    data: &SpectrumData,
    accent: Hsla,
    p: &Palette,
    compact: bool,
    eq_backdrop: bool,
    window: &mut Window,
) {
    let w = f32::from(b.size.width).max(1.0);
    let h = f32::from(b.size.height).max(1.0);
    let ox = f32::from(b.origin.x);
    let oy = f32::from(b.origin.y);

    let gap = if compact {
        1.0
    } else if eq_backdrop {
        2.0
    } else {
        2.5
    };
    let (start_x, bar_w, step) = snapped_spectrum_layout(ox, w, gap, SPECTRUM_BANDS);
    let cap_r = (bar_w * 0.45).clamp(1.0, if compact { 1.75 } else { 3.0 });
    let tick_h = if compact { 1.5 } else { 2.0 };
    let usable_h = (h - 2.0).max(1.0);

    // Subtle baseline anchor
    if !eq_backdrop {
        window.paint_quad(fill(
            bounds(
                point(px(ox), px((oy + h - 1.0).round())),
                size(px(w), px(1.0)),
            ),
            p.border_subtle,
        ));
    }

    let (top_alpha, bot_alpha, peak_alpha) = if eq_backdrop {
        (0.28, 0.05, 0.48)
    } else if compact {
        (0.92, 0.28, 0.94)
    } else {
        (0.84, 0.22, 0.95)
    };

    for i in 0..SPECTRUM_BANDS {
        let level = spectrum_db_to_ratio(data.bands_db[i]);
        let peak = spectrum_db_to_ratio(data.peaks_db[i]).max(level);
        let x = start_x + i as f32 * step;

        let bar_tint = if data.bands_db[i] >= -3.0 {
            p.danger
        } else if data.bands_db[i] >= -10.0 {
            p.warn
        } else {
            accent
        };

        if level > 0.008 {
            let bar_h = (level * usable_h).max(2.0);
            let y = oy + h - bar_h;
            let bar_bounds = bounds(point(px(x), px(y)), size(px(bar_w), px(bar_h)));
            let grad = linear_gradient(
                180.0,
                linear_color_stop(alpha(bar_tint, top_alpha), 0.0),
                linear_color_stop(alpha(accent, bot_alpha), 1.0),
            );
            window.paint_quad(quad(
                bar_bounds,
                Corners {
                    top_left: px(cap_r),
                    top_right: px(cap_r),
                    bottom_left: px(0.0),
                    bottom_right: px(0.0),
                },
                grad,
                Edges::default(),
                Hsla::transparent_black(),
                BorderStyle::Solid,
            ));
        } else if !eq_backdrop {
            // Subtle 2px matte floor ticks keep quiet RTA boxes readable like precision hardware.
            let floor_h = 2.0_f32.min(h);
            window.paint_quad(quad(
                bounds(
                    point(px(x), px(oy + h - floor_h)),
                    size(px(bar_w), px(floor_h)),
                ),
                Corners {
                    top_left: px(1.0),
                    top_right: px(1.0),
                    bottom_left: px(0.0),
                    bottom_right: px(0.0),
                },
                alpha(p.text_muted, 0.26),
                Edges::default(),
                Hsla::transparent_black(),
                BorderStyle::Solid,
            ));
        }

        if peak > 0.015 {
            let peak_tint = if data.peaks_db[i] >= -3.0 {
                p.danger
            } else if data.peaks_db[i] >= -10.0 {
                p.warn
            } else {
                accent
            };
            let py = (oy + h - peak * usable_h - tick_h).clamp(oy, oy + h - tick_h);
            window.paint_quad(quad(
                bounds(point(px(x), px(py)), size(px(bar_w), px(tick_h))),
                Corners::all(px(1.0)),
                alpha(peak_tint, peak_alpha),
                Edges::default(),
                Hsla::transparent_black(),
                BorderStyle::Solid,
            ));
        }
    }
}

/// Smooths a 32-band anchor polyline via quadratic midpoint subdivision so the
/// Studio Dock `Curve` analyzer glides like a hardware RTA without jagged triangles.
pub(crate) fn smooth_spectrum_curve(anchors: &[(f32, f32)]) -> Vec<(f32, f32)> {
    if anchors.len() <= 2 {
        return anchors.to_vec();
    }
    let mut out = Vec::with_capacity(anchors.len() * 3);
    out.push(anchors[0]);
    for i in 0..anchors.len() - 1 {
        let p0 = anchors[i];
        let p1 = anchors[i + 1];
        let mid = ((p0.0 + p1.0) * 0.5, (p0.1 + p1.1) * 0.5);
        if i == 0 {
            out.push(mid);
            continue;
        }
        let prev = anchors[i - 1];
        let prev_mid = ((prev.0 + p0.0) * 0.5, (prev.1 + p0.1) * 0.5);
        // Quadratic Bezier from prev_mid -> mid with control p0 at t = 0.33, 0.67, 1.0.
        for t in [0.333_333_34_f32, 0.666_666_7, 1.0] {
            let u = 1.0 - t;
            let x = u * u * prev_mid.0 + 2.0 * u * t * p0.0 + t * t * mid.0;
            let y = u * u * prev_mid.1 + 2.0 * u * t * p0.1 + t * t * mid.1;
            out.push((x, y));
        }
    }
    if let Some(&last) = anchors.last() {
        out.push(last);
    }
    out
}

fn paint_studio_gridlines(ox: f32, oy: f32, w: f32, h: f32, p: &Palette, window: &mut Window) {
    let usable_h = (h - 2.0).max(1.0);
    for db in [-12.0_f32, -24.0, -48.0] {
        let ratio = spectrum_db_to_ratio(db);
        let y = (oy + h - ratio * usable_h).round();
        window.paint_quad(fill(
            bounds(point(px(ox), px(y)), size(px(w), px(1.0))),
            p.border_subtle,
        ));
    }
}

/// Paints the full-size Studio Dock live 32-band FFT spectrum in any of the three
/// selectable studio styles (`Bars`, `Curve`, or `Mirror`).
pub fn paint_studio_spectrum(
    b: Bounds<Pixels>,
    data: &SpectrumData,
    style: SpectrumStyle,
    accent: Hsla,
    p: &Palette,
    window: &mut Window,
) {
    let w = f32::from(b.size.width).max(1.0);
    let h = f32::from(b.size.height).max(1.0);
    let ox = f32::from(b.origin.x);
    let oy = f32::from(b.origin.y);

    match style {
        SpectrumStyle::Bars => {
            paint_studio_gridlines(ox, oy, w, h, p, window);
            paint_spectrum_bands(b, data, accent, p, false, false, window);
        }
        SpectrumStyle::Curve => {
            paint_studio_gridlines(ox, oy, w, h, p, window);
            let usable_h = (h - 3.0).max(1.0);
            let base_y = (oy + h - 1.0).round();

            window.paint_quad(fill(
                bounds(point(px(ox), px(base_y)), size(px(w), px(1.0))),
                p.border_subtle,
            ));

            let mut level_anchors = Vec::with_capacity(SPECTRUM_BANDS);
            let mut peak_anchors = Vec::with_capacity(SPECTRUM_BANDS);
            let max_idx = (SPECTRUM_BANDS - 1).max(1) as f32;
            for i in 0..SPECTRUM_BANDS {
                let x = ox + (i as f32 / max_idx) * w;
                let lvl = spectrum_db_to_ratio(data.bands_db[i]);
                let pk = spectrum_db_to_ratio(data.peaks_db[i]).max(lvl);
                level_anchors.push((x, (base_y - lvl * usable_h).clamp(oy + 1.0, base_y)));
                peak_anchors.push((x, (base_y - pk * usable_h).clamp(oy + 1.0, base_y)));
            }

            let level_pts: Vec<Point<Pixels>> = smooth_spectrum_curve(&level_anchors)
                .into_iter()
                .map(|(x, y)| point(px(x), px(y)))
                .collect();
            let peak_pts: Vec<Point<Pixels>> = smooth_spectrum_curve(&peak_anchors)
                .into_iter()
                .map(|(x, y)| point(px(x), px(y)))
                .collect();

            if let (Some(&first), Some(&last)) = (level_pts.first(), level_pts.last()) {
                let mut area = PathBuilder::fill();
                area.move_to(point(first.x, px(base_y)));
                for &pt in &level_pts {
                    area.line_to(pt);
                }
                area.line_to(point(last.x, px(base_y)));
                area.close();
                if let Ok(path) = area.build() {
                    window.paint_path(path, alpha(accent, 0.16));
                }

                if let Some(&pk_first) = peak_pts.first() {
                    let mut pk_stroke = PathBuilder::stroke(px(1.25));
                    pk_stroke.move_to(pk_first);
                    for &pt in &peak_pts[1..] {
                        pk_stroke.line_to(pt);
                    }
                    if let Ok(path) = pk_stroke.build() {
                        window.paint_path(path, alpha(accent, 0.36));
                    }
                }

                let mut contour = PathBuilder::stroke(px(2.0));
                contour.move_to(first);
                for &pt in &level_pts[1..] {
                    contour.line_to(pt);
                }
                if let Ok(path) = contour.build() {
                    window.paint_path(path, alpha(accent, 0.92));
                }
            }
        }
        SpectrumStyle::Mirror => {
            let mid_y = (oy + h * 0.5).round();
            let half_max = (h * 0.46).max(2.0);
            // Center reference hairline + subtle quarter guides
            window.paint_quad(fill(
                bounds(point(px(ox), px(mid_y)), size(px(w), px(1.0))),
                p.border_subtle,
            ));
            let dy = (half_max * 0.5).round();
            window.paint_quad(fill(
                bounds(point(px(ox), px(mid_y - dy)), size(px(w), px(1.0))),
                alpha(p.text_muted, 0.08),
            ));
            window.paint_quad(fill(
                bounds(point(px(ox), px(mid_y + dy)), size(px(w), px(1.0))),
                alpha(p.text_muted, 0.08),
            ));

            let gap = 2.5;
            let (start_x, bar_w, step) = snapped_spectrum_layout(ox, w, gap, SPECTRUM_BANDS);
            let cap_r = (bar_w * 0.48).clamp(1.25, 3.0);

            for i in 0..SPECTRUM_BANDS {
                let level = spectrum_db_to_ratio(data.bands_db[i]);
                let peak = spectrum_db_to_ratio(data.peaks_db[i]).max(level);
                let x = start_x + i as f32 * step;
                let bar_tint = if data.bands_db[i] >= -3.0 {
                    p.danger
                } else if data.bands_db[i] >= -10.0 {
                    p.warn
                } else {
                    accent
                };

                if level > 0.008 {
                    let half_h = (level * half_max).max(2.0);
                    window.paint_quad(quad(
                        bounds(
                            point(px(x), px(mid_y - half_h)),
                            size(px(bar_w), px(half_h * 2.0)),
                        ),
                        Corners::all(px(cap_r)),
                        alpha(bar_tint, 0.78),
                        Edges::default(),
                        Hsla::transparent_black(),
                        BorderStyle::Solid,
                    ));
                } else {
                    window.paint_quad(quad(
                        bounds(point(px(x), px(mid_y - 1.0)), size(px(bar_w), px(2.0))),
                        Corners::all(px(1.0)),
                        alpha(p.text_muted, 0.28),
                        Edges::default(),
                        Hsla::transparent_black(),
                        BorderStyle::Solid,
                    ));
                }

                if peak > 0.02 {
                    let peak_tint = if data.peaks_db[i] >= -3.0 {
                        p.danger
                    } else if data.peaks_db[i] >= -10.0 {
                        p.warn
                    } else {
                        accent
                    };
                    let pk_off = (peak * half_max).clamp(2.0, half_max);
                    let tick_h = 1.75;
                    window.paint_quad(quad(
                        bounds(
                            point(px(x), px((mid_y - pk_off - tick_h).max(oy))),
                            size(px(bar_w), px(tick_h)),
                        ),
                        Corners::all(px(1.0)),
                        alpha(peak_tint, 0.90),
                        Edges::default(),
                        Hsla::transparent_black(),
                        BorderStyle::Solid,
                    ));
                    window.paint_quad(quad(
                        bounds(
                            point(px(x), px((mid_y + pk_off).min(oy + h - tick_h))),
                            size(px(bar_w), px(tick_h)),
                        ),
                        Corners::all(px(1.0)),
                        alpha(peak_tint, 0.65),
                        Edges::default(),
                        Hsla::transparent_black(),
                        BorderStyle::Solid,
                    ));
                }
            }
        }
    }
}

/// 21st.dev-grade 32-band logarithmic spectrum visualizer with smooth translucent gradient
/// bars, rounded bar caps, and crisp peak-hold ticks (`-72 dB` to `0 dB`).
pub fn render_spectrum_bars(
    data: &SpectrumData,
    accent: Hsla,
    p: &Palette,
    height_px: f32,
    compact: bool,
) -> Div {
    let snapshot = *data;
    let palette = *p;
    div().w_full().h(px(height_px)).child(
        canvas(
            |b, _, _| b,
            move |b, _, window, _| {
                paint_spectrum_bands(b, &snapshot, accent, &palette, compact, false, window);
            },
        )
        .size_full(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spectrum_db_to_ratio_maps_floor_mid_ceiling_and_nan() {
        assert_eq!(spectrum_db_to_ratio(SPECTRUM_FLOOR_DB), 0.0);
        assert_eq!(spectrum_db_to_ratio(-120.0), 0.0);
        assert_eq!(spectrum_db_to_ratio(f32::NAN), 0.0);
        assert!((spectrum_db_to_ratio(-36.0) - 0.5).abs() < 1e-6);
        assert_eq!(spectrum_db_to_ratio(0.0), 1.0);
        assert_eq!(spectrum_db_to_ratio(6.0), 1.0);
    }

    #[test]
    fn smooth_spectrum_curve_preserves_endpoints_and_monotonic_x() {
        let anchors: Vec<(f32, f32)> = (0..SPECTRUM_BANDS)
            .map(|i| (i as f32 * 10.0, if i % 2 == 0 { 20.0 } else { 80.0 }))
            .collect();
        let smoothed = smooth_spectrum_curve(&anchors);
        assert!(smoothed.len() > anchors.len());
        assert_eq!(smoothed.first(), anchors.first());
        assert_eq!(smoothed.last(), anchors.last());
        for pair in smoothed.windows(2) {
            assert!(
                pair[1].0 >= pair[0].0 - 1e-4,
                "x must stay non-decreasing: {:?} -> {:?}",
                pair[0],
                pair[1]
            );
            assert!(pair[0].1.is_finite() && pair[1].1.is_finite());
        }
    }
}
