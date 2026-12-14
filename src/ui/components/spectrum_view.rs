//! Real-time 32-band logarithmic FFT spectrum visualizer (`20 Hz` – `20 kHz`, `-72 dBFS` .. `0 dBFS`).
//!
//! Purely event-driven: paints strictly from `MeterSnapshot::master_spectrum` or
//! `MeterSnapshot::selected_spectrum` with zero timers or animation loops, pixel-snapped
//! bar geometry (no sub-pixel shimmer), and smooth ballistic peak-hold ticks.

use gpui::{
    bounds, canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, quad,
    size, BorderStyle, Bounds, Corners, Div, Edges, Hsla, Pixels, Window,
};

use crate::domain::models::{SpectrumData, SPECTRUM_BANDS, SPECTRUM_FLOOR_DB};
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
        alpha(p.border_subtle, 0.75),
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
            alpha(p.border_subtle, 0.7),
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
}
