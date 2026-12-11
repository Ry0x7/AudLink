//! Pixel-accurate 24×24 Lucide / Phosphor-grade studio vector icons (1.75px stroke,
//! optically balanced grid geometry, crisp rounded joins, subtle duotone alpha layers).
//!
//! GPUI renders SVGs as tinted alpha masks colored by `text_color`, so duotone depth comes
//! from `fill="currentColor" fill-opacity=".22"` under full-strength vector strokes.

use gpui::{
    bounds, canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, quad, size,
    svg, BorderStyle, Corners, Div, Edges, Hsla, Svg,
};

use crate::ui::theme::{alpha, Palette};

macro_rules! line_icon {
    ($(#[$meta:meta])* $name:ident, $body:literal) => {
        $(#[$meta])*
        pub const $name: &[u8] = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">"#,
            $body,
            "</svg>"
        )
        .as_bytes();
    };
}

// --- Source & studio hardware glyphs (Lucide/Phosphor balanced duotone) ---

line_icon!(
    WAVE,
    r#"<path d="M2 12h2M6 8v8M10 4v16M14 7v10M18 9v6M22 12h0"/>"#
);
line_icon!(
    HEADPHONES,
    r#"<path d="M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a9 9 0 0 1 18 0v7a2 2 0 0 1-2 2h-1a2 2 0 0 1-2-2v-3a2 2 0 0 1 2-2h3"/><rect x="3" y="14" width="5" height="7" rx="2" fill="currentColor" fill-opacity=".22" stroke="none"/><rect x="16" y="14" width="5" height="7" rx="2" fill="currentColor" fill-opacity=".22" stroke="none"/>"#
);
line_icon!(
    IEM_EARPHONE,
    r#"<path d="M7.5 4.5a4.5 4.5 0 0 1 4.5 4.5v2a3.5 3.5 0 0 1-3.5 3.5H7a2.5 2.5 0 0 1-2.5-2.5V8A3.5 3.5 0 0 1 7.5 4.5z" fill="currentColor" fill-opacity=".22"/><path d="M16.5 4.5A4.5 4.5 0 0 0 12 9v2a3.5 3.5 0 0 0 3.5 3.5H17a2.5 2.5 0 0 0 2.5-2.5V8a3.5 3.5 0 0 0-3-3.5z" fill="currentColor" fill-opacity=".22"/><path d="M8 14.5V19a2 2 0 0 0 2 2h4a2 2 0 0 0 2-2v-4.5M12 19v2"/>"#
);
line_icon!(
    SPEAKERS_DUAL,
    r#"<rect x="2.5" y="4" width="8.5" height="16" rx="2" fill="currentColor" fill-opacity=".22"/><circle cx="6.75" cy="14.5" r="2.25"/><path d="M6.75 8h.01"/><rect x="13" y="4" width="8.5" height="16" rx="2" fill="currentColor" fill-opacity=".22"/><circle cx="17.25" cy="14.5" r="2.25"/><path d="M17.25 8h.01"/>"#
);
line_icon!(
    BROADCAST,
    r#"<circle cx="12" cy="12" r="2" fill="currentColor" fill-opacity=".35"/><path d="M16.24 7.76a6 6 0 0 1 0 8.48M7.76 16.24a6 6 0 0 1 0-8.48M19.07 4.93a10 10 0 0 1 0 14.14M4.93 19.07a10 10 0 0 1 0-14.14"/>"#
);
line_icon!(
    MICROPHONE,
    r#"<rect x="9" y="2.5" width="6" height="11.5" rx="3" fill="currentColor" fill-opacity=".22"/><path d="M5 10.5v1a7 7 0 0 0 14 0v-1M12 18.5V22M8.5 22h7"/>"#
);
line_icon!(
    GAMEPAD,
    r#"<rect x="2.5" y="6" width="19" height="12" rx="4" fill="currentColor" fill-opacity=".22"/><path d="M6.5 12h4M8.5 10v4M15.5 13h.01M17.5 11h.01"/>"#
);
line_icon!(
    MUSIC,
    r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3" fill="currentColor" fill-opacity=".22"/><circle cx="18" cy="16" r="3" fill="currentColor" fill-opacity=".22"/>"#
);
line_icon!(
    WAVEFORM,
    r#"<rect x="2.5" y="5" width="19" height="14" rx="3.5" fill="currentColor" fill-opacity=".18"/><path d="M6.5 10.5v3M10 8.5v7M13.5 7v10M17 9.5v5"/>"#
);
line_icon!(
    GLOBE,
    r#"<circle cx="12" cy="12" r="9.5" fill="currentColor" fill-opacity=".18"/><path d="M2.5 12h19M12 2.5a14.5 14.5 0 0 1 0 19M12 2.5a14.5 14.5 0 0 0 0 19"/>"#
);
line_icon!(
    SPEAKER,
    r#"<rect x="5" y="2.5" width="14" height="19" rx="2.5" fill="currentColor" fill-opacity=".22"/><circle cx="12" cy="14" r="3.5"/><path d="M12 6.5h.01"/>"#
);
line_icon!(
    SPARKLES,
    r#"<path d="M9.9 3.4l1.5 4.2 4.2 1.5-4.2 1.5-1.5 4.2-1.5-4.2-4.2-1.5 4.2-1.5z" fill="currentColor" fill-opacity=".22"/><path d="M18 14.5l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8z"/>"#
);
line_icon!(
    SLIDERS,
    r#"<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2.2" fill="currentColor" fill-opacity=".22"/><circle cx="9" cy="17" r="2.2" fill="currentColor" fill-opacity=".22"/>"#
);
line_icon!(
    AUDIOPHILE_WAVE,
    r#"<rect x="2.5" y="4.5" width="19" height="15" rx="3.5" fill="currentColor" fill-opacity=".16"/><path d="M5.5 12h2l1.6-4.5 2.4 9 2.4-7.5 1.8 5 1.3-2h1.5"/>"#
);
line_icon!(
    SHIELD_CHECK,
    r#"<path d="M12 2.5l7.5 3v5.8c0 5-3.2 8.7-7.5 10.2-4.3-1.5-7.5-5.2-7.5-10.2V5.5z" fill="currentColor" fill-opacity=".22"/><path d="M8.8 12.2l2.2 2.2 4.4-4.6"/>"#
);
line_icon!(
    SPECTRUM_BARS,
    r#"<path d="M4 18v-5M8 18V9M12 18V5M16 18v-7M20 18v-3"/><path d="M3 20.5h18" stroke-opacity=".4"/>"#
);
line_icon!(
    ALERT_TRIANGLE,
    r#"<path d="M10.3 3.9L2.2 18a2 2 0 0 0 1.7 3h16.2a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z" fill="currentColor" fill-opacity=".22"/><path d="M12 9.5v4.5M12 17.2h.01"/>"#
);

// --- Navigation & Layout glyphs ---

line_icon!(
    BRAND,
    r#"<path d="M2.5 17.5h19" stroke-opacity=".35"/><path d="M5 17.5v-4M7.3 17.5v-7M9.6 17.5v-5.2M12 17.5v-11M14.4 17.5v-8M16.7 17.5v-5.5M19 17.5v-3.5"/>"#
);
line_icon!(
    MIXER,
    r#"<path d="M6 4v16M12 4v16M18 4v16"/><rect x="3.75" y="13" width="4.5" height="3.5" rx="1.2" fill="currentColor" fill-opacity=".35"/><rect x="9.75" y="7" width="4.5" height="3.5" rx="1.2" fill="currentColor" fill-opacity=".35"/><rect x="15.75" y="10.5" width="4.5" height="3.5" rx="1.2" fill="currentColor" fill-opacity=".35"/>"#
);
line_icon!(
    LAYOUT_VERTICAL,
    r#"<rect x="3" y="4" width="5" height="16" rx="1.5" fill="currentColor" fill-opacity=".22"/><rect x="9.5" y="4" width="5" height="16" rx="1.5"/><rect x="16" y="4" width="5" height="16" rx="1.5" fill="currentColor" fill-opacity=".22"/>"#
);
line_icon!(
    LAYOUT_HORIZONTAL,
    r#"<rect x="3.5" y="3.5" width="17" height="4.8" rx="1.5" fill="currentColor" fill-opacity=".22"/><rect x="3.5" y="9.6" width="17" height="4.8" rx="1.5"/><rect x="3.5" y="15.7" width="17" height="4.8" rx="1.5" fill="currentColor" fill-opacity=".22"/>"#
);
line_icon!(
    PAD_GRID,
    r#"<rect x="3.5" y="3.5" width="7.5" height="7.5" rx="2" fill="currentColor" fill-opacity=".28"/><rect x="13" y="3.5" width="7.5" height="7.5" rx="2"/><rect x="3.5" y="13" width="7.5" height="7.5" rx="2"/><rect x="13" y="13" width="7.5" height="7.5" rx="2" fill="currentColor" fill-opacity=".28"/>"#
);
line_icon!(
    TAPE_REEL,
    r#"<rect x="2.5" y="5.5" width="19" height="13" rx="3" fill="currentColor" fill-opacity=".16"/><circle cx="8.5" cy="11.5" r="2.75" fill="currentColor" fill-opacity=".28"/><circle cx="15.5" cy="11.5" r="2.75" fill="currentColor" fill-opacity=".28"/><path d="M8.5 14.5h7"/>"#
);
line_icon!(
    EQ_BANDS,
    r#"<path d="M4.5 4v16M9.5 4v16M14.5 4v16M19.5 4v16"/><circle cx="4.5" cy="15" r="2" fill="currentColor" fill-opacity=".32"/><circle cx="9.5" cy="8.5" r="2" fill="currentColor" fill-opacity=".32"/><circle cx="14.5" cy="13.5" r="2" fill="currentColor" fill-opacity=".32"/><circle cx="19.5" cy="9" r="2" fill="currentColor" fill-opacity=".32"/>"#
);
line_icon!(
    ROUTING,
    r#"<path d="M5 5h14M5 12h14M5 19h14M5 5v14M12 5v14M19 5v14" stroke-opacity=".35"/><circle cx="5" cy="5" r="2.1" fill="currentColor"/><circle cx="12" cy="12" r="2.1" fill="currentColor"/><circle cx="19" cy="19" r="2.1" fill="currentColor"/><circle cx="19" cy="5" r="2.1" fill="currentColor" fill-opacity=".22"/>"#
);
line_icon!(
    GEAR,
    r#"<circle cx="12" cy="12" r="3" fill="currentColor" fill-opacity=".22"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.08a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.08a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/>"#
);
line_icon!(
    SIDEBAR,
    r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M9 4v16M15.5 9.5L13 12l2.5 2.5"/><rect x="3" y="4" width="6" height="16" rx="2.5" fill="currentColor" fill-opacity=".22" stroke="none"/>"#
);
line_icon!(
    MINI_WINDOW,
    r#"<rect x="3" y="4" width="18" height="16" rx="3"/><rect x="11.5" y="11" width="7" height="6" rx="1.5" fill="currentColor" fill-opacity=".35"/>"#
);
line_icon!(
    PLUG,
    r#"<path d="M9 2.5v4.5M15 2.5v4.5"/><path d="M6.5 7h11v4a5.5 5.5 0 0 1-11 0z" fill="currentColor" fill-opacity=".22"/><path d="M12 16.5v5"/>"#
);
line_icon!(
    PLAY,
    r#"<path d="M7.5 5.2l11.5 6.8-11.5 6.8z" fill="currentColor" fill-opacity=".28"/>"#
);
line_icon!(ARROW_UP, r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#);
line_icon!(ARROW_DOWN, r#"<path d="M12 5v14M6 13l6 6 6-6"/>"#);
line_icon!(
    REFRESH,
    r#"<path d="M21 12a9 9 0 0 0-9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M3 12a9 9 0 0 0 9 9 9.75 9.75 0 0 0 6.74-2.74L21 16"/><path d="M16 16h5v5"/>"#
);
line_icon!(
    SEARCH,
    r#"<circle cx="11" cy="11" r="7"/><path d="M20.5 20.5l-4.35-4.35"/>"#
);
line_icon!(
    PENCIL,
    r#"<path d="M17 3a2.83 2.83 0 1 1 4 4L7.5 20.5 2.5 21.5l1-5z" fill="currentColor" fill-opacity=".18"/><path d="M15 5l4 4"/>"#
);

// --- Utility & Window Control glyphs ---

line_icon!(
    LINK,
    r#"<path d="M10 13a5 5 0 0 0 7.54.54l2.5-2.5a5 5 0 0 0-7.07-7.07l-1.5 1.5"/><path d="M14 11a5 5 0 0 0-7.54-.54l-2.5 2.5a5 5 0 0 0 7.07 7.07l1.5-1.5"/>"#
);
line_icon!(
    UNLINK,
    r#"<path d="M14.5 6.5l1.5-1.5a4.5 4.5 0 0 1 6.36 6.36l-1.5 1.5M9.5 17.5L8 19a4.5 4.5 0 0 1-6.36-6.36l1.5-1.5M3.5 3.5l17 17"/>"#
);
line_icon!(
    VOLUME,
    r#"<path d="M11 5L6 9H3a1 1 0 0 0-1 1v4a1 1 0 0 0 1 1h3l5 4z" fill="currentColor" fill-opacity=".22"/><path d="M15.54 8.46a5 5 0 0 1 0 7.07M19.07 4.93a10 10 0 0 1 0 14.14"/>"#
);
line_icon!(
    VOLUME_MUTED,
    r#"<path d="M11 5L6 9H3a1 1 0 0 0-1 1v4a1 1 0 0 0 1 1h3l5 4z" fill="currentColor" fill-opacity=".18"/><path d="M16 9l6 6M22 9l-6 6"/>"#
);
line_icon!(
    RECORD_DOT,
    r#"<circle cx="12" cy="12" r="6" fill="currentColor"/>"#
);
line_icon!(
    STOP_SQUARE,
    r#"<rect x="6" y="6" width="12" height="12" rx="2" fill="currentColor"/>"#
);
line_icon!(
    FOLDER,
    r#"<path d="M3 7a2 2 0 0 1 2-2h4.2l2 2.2H19a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" fill="currentColor" fill-opacity=".2"/>"#
);
line_icon!(
    EYE,
    r#"<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7-10-7-10-7z"/><circle cx="12" cy="12" r="3" fill="currentColor" fill-opacity=".22"/>"#
);
line_icon!(
    EYE_OFF,
    r#"<path d="M9.9 5.3A10 10 0 0 1 12 5c6.5 0 10 7 10 7a17 17 0 0 1-3.1 4.1M6.6 6.8C3.5 8.9 2 12 2 12s3.5 7 10 7a9.7 9.7 0 0 0 4.8-1.3M10 10a3 3 0 0 0 4 4M3 3l18 18"/>"#
);
line_icon!(PLUS, r#"<path d="M12 5v14M5 12h14"/>"#);
line_icon!(
    TRASH,
    r#"<path d="M3.5 6h17M8.5 6V4a1.5 1.5 0 0 1 1.5-1.5h4A1.5 1.5 0 0 1 15.5 4v2M6 6l1 14a2 2 0 0 0 2 1.8h6a2 2 0 0 0 2-1.8l1-14M10 11v6M14 11v6"/>"#
);
line_icon!(CHEVRON_DOWN, r#"<path d="M6 9l6 6 6-6"/>"#);
line_icon!(CHEVRON_LEFT, r#"<path d="M15 6l-6 6 6 6"/>"#);
line_icon!(CHEVRON_RIGHT, r#"<path d="M9 6l6 6-6 6"/>"#);
line_icon!(CHECK, r#"<path d="M4.5 12.5l5 5L19.5 7"/>"#);
line_icon!(
    HELP_CIRCLE,
    r#"<circle cx="12" cy="12" r="9" fill="currentColor" fill-opacity=".22"/><path d="M9.6 9.3a2.5 2.5 0 0 1 4.85.85c0 1.65-2.45 2.25-2.45 3.85M12 17h.01"/>"#
);
line_icon!(
    SUN,
    r#"<circle cx="12" cy="12" r="4" fill="currentColor" fill-opacity=".22"/><path d="M12 2v2.5M12 19.5V22M4.93 4.93l1.77 1.77M17.3 17.3l1.77 1.77M2 12h2.5M19.5 12H22M4.93 19.07l1.77-1.77M17.3 6.7l1.77-1.77"/>"#
);
line_icon!(
    MOON,
    r#"<path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" fill="currentColor" fill-opacity=".22"/>"#
);
line_icon!(
    MORE,
    r#"<circle cx="5" cy="12" r="1.4" fill="currentColor"/><circle cx="12" cy="12" r="1.4" fill="currentColor"/><circle cx="19" cy="12" r="1.4" fill="currentColor"/>"#
);
line_icon!(WIN_MIN, r#"<path d="M5 12h14"/>"#);
line_icon!(
    WIN_MAX,
    r#"<rect x="5" y="5" width="14" height="14" rx="2"/>"#
);
line_icon!(
    WIN_RESTORE,
    r#"<rect x="4.5" y="8" width="11.5" height="11.5" rx="1.8"/><path d="M8 8V6a1.5 1.5 0 0 1 1.5-1.5h8A1.8 1.8 0 0 1 19.3 6.3v8a1.5 1.5 0 0 1-1.5 1.5H16"/>"#
);
line_icon!(WIN_CLOSE, r#"<path d="M6 6l12 12M18 6L6 18"/>"#);

/// Tinted, fixed-size vector icon. GPUI draws SVGs as alpha masks colored by `text_color`.
pub fn icon(data: &'static [u8], size: f32, color: Hsla) -> Svg {
    svg()
        .data(data)
        .size(px(size))
        .text_color(color)
        .flex_none()
}

/// Approved "Horizon Cut" dual-color AudLink brand badge: 7 flat-bottomed precision bars
/// sliced along a subtle horizon line (6 `p.ink` bars + signature `p.blue` peak bar) inside
/// a theme-synced squircle (deep gradient on dark themes, soft card gradient on light ones).
pub fn brand_mark(size_px: f32, p: &Palette) -> Div {
    let radius = (size_px * 0.27).clamp(5.0, 11.0);
    let accent = p.blue;
    let (ink, horizon) = (p.ink, alpha(p.ink, 0.30));
    let (top, bottom, border) = if p.is_dark {
        (p.elevated, p.inset, p.hairline)
    } else {
        (p.card, p.elevated, alpha(p.blue, 0.45))
    };
    div()
        .flex_none()
        .size(px(size_px))
        .rounded(px(radius))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(top, 0.0),
            linear_color_stop(bottom, 1.0),
        ))
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .child(
            canvas(
                |b, _, _| b,
                move |b, _, window, _| {
                    const HEIGHTS: [f32; 7] = [0.24, 0.48, 0.36, 0.78, 0.56, 0.38, 0.20];
                    const PEAK_IDX: usize = 3;

                    let w = f32::from(b.size.width).max(1.0);
                    let h = f32::from(b.size.height).max(1.0);
                    let ox = f32::from(b.origin.x);
                    let oy = f32::from(b.origin.y);

                    let pad_x = w * 0.16;
                    let usable_w = (w - pad_x * 2.0).max(4.0);
                    let horizon_y = oy + h * 0.74;
                    let max_bar_h = h * 0.56;
                    let gap = (usable_w * 0.065).max(1.0);
                    let bar_w = ((usable_w - gap * 6.0) / 7.0).max(1.4);
                    let cap_r = (bar_w * 0.45).min(2.0);

                    // Subtle horizon slice line across the squircle
                    window.paint_quad(quad(
                        bounds(
                            point(px(ox + pad_x * 0.65), px(horizon_y)),
                            size(px(w - pad_x * 1.3), px((h * 0.04).clamp(1.0, 1.5))),
                        ),
                        Corners::all(px(0.5)),
                        horizon,
                        Edges::default(),
                        Hsla::transparent_black(),
                        BorderStyle::Solid,
                    ));

                    // 7 flat-bottomed vertical bars rising cleanly off the horizon cut
                    for (idx, &frac) in HEIGHTS.iter().enumerate() {
                        let bh = (max_bar_h * frac).max(2.0);
                        let x = ox + pad_x + idx as f32 * (bar_w + gap);
                        let y = horizon_y - bh;
                        let fill_color = if idx == PEAK_IDX { accent } else { ink };
                        window.paint_quad(quad(
                            bounds(point(px(x), px(y)), size(px(bar_w), px(bh))),
                            Corners {
                                top_left: px(cap_r),
                                top_right: px(cap_r),
                                bottom_left: px(0.0),
                                bottom_right: px(0.0),
                            },
                            fill_color,
                            Edges::default(),
                            Hsla::transparent_black(),
                            BorderStyle::Solid,
                        ));
                    }
                },
            )
            .size_full(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_well_formed_line_svgs() {
        let all = [
            HELP_CIRCLE,
            WAVE,
            HEADPHONES,
            IEM_EARPHONE,
            SPEAKERS_DUAL,
            BROADCAST,
            MICROPHONE,
            GAMEPAD,
            MUSIC,
            WAVEFORM,
            GLOBE,
            SPEAKER,
            SPARKLES,
            SLIDERS,
            AUDIOPHILE_WAVE,
            SHIELD_CHECK,
            SPECTRUM_BARS,
            ALERT_TRIANGLE,
            BRAND,
            MIXER,
            LAYOUT_VERTICAL,
            LAYOUT_HORIZONTAL,
            PAD_GRID,
            TAPE_REEL,
            EQ_BANDS,
            ROUTING,
            GEAR,
            SIDEBAR,
            MINI_WINDOW,
            PLUG,
            PLAY,
            ARROW_UP,
            ARROW_DOWN,
            REFRESH,
            SEARCH,
            PENCIL,
            LINK,
            UNLINK,
            VOLUME,
            VOLUME_MUTED,
            RECORD_DOT,
            STOP_SQUARE,
            FOLDER,
            EYE,
            EYE_OFF,
            PLUS,
            TRASH,
            CHEVRON_DOWN,
            CHEVRON_LEFT,
            CHEVRON_RIGHT,
            CHECK,
            SUN,
            MOON,
            MORE,
            WIN_MIN,
            WIN_MAX,
            WIN_RESTORE,
            WIN_CLOSE,
        ];
        for data in all {
            let text = std::str::from_utf8(data).expect("utf8");
            assert!(text.starts_with("<svg ") && text.ends_with("</svg>"));
            assert!(text.contains(r#"stroke-width="1.75""#));
            assert!(text.contains(r#"stroke-linecap="round""#));
            assert_eq!(text.matches('<').count(), text.matches('>').count());
        }
    }

    #[test]
    fn duotone_layers_use_alpha_only_fills() {
        let mic = std::str::from_utf8(MICROPHONE).expect("utf8");
        assert!(mic.contains(r#"fill="currentColor" fill-opacity=".22""#));
        let shield = std::str::from_utf8(SHIELD_CHECK).expect("utf8");
        assert!(shield.contains(r#"fill="currentColor" fill-opacity=".22""#));
    }
}
