//! Razor-sharp pure-stroke Lucide icons (24x24 grid, 2px round strokes, zero fills) from the
//! `gpui-kit` asset bundle. Only the glyphs listed in [`AppIcons`] are embedded in the binary.
//!
//! GPUI renders SVGs as tinted alpha masks colored by `text_color`.

use gpui::assets::IconName;
use gpui::{
    bounds, canvas, div, point, prelude::*, px, quad, size, svg, BorderStyle, Corners, Div, Edges,
    Hsla, Svg,
};

use crate::ui::design::theme::{alpha, Palette};

// --- Source & studio hardware glyphs ---

pub const WAVE: IconName = IconName::AudioLines;
pub const HEADPHONES: IconName = IconName::Headphones;
pub const IEM_EARPHONE: IconName = IconName::Ear;
pub const SPEAKERS_DUAL: IconName = IconName::Speaker;
pub const BROADCAST: IconName = IconName::Radio;
pub const MICROPHONE: IconName = IconName::Mic;
pub const GAMEPAD: IconName = IconName::Gamepad2;
pub const MUSIC: IconName = IconName::Music;
pub const WAVEFORM: IconName = IconName::AudioWaveform;
pub const GLOBE: IconName = IconName::Globe;
pub const SPEAKER: IconName = IconName::MonitorSpeaker;
pub const SPARKLES: IconName = IconName::Sparkles;
pub const SLIDERS: IconName = IconName::SlidersHorizontal;
pub const AUDIOPHILE_WAVE: IconName = IconName::Activity;
pub const SHIELD_CHECK: IconName = IconName::ShieldCheck;
pub const SPECTRUM_BARS: IconName = IconName::ChartNoAxesColumn;
pub const ALERT_TRIANGLE: IconName = IconName::TriangleAlert;

// --- Navigation & layout glyphs (20px sidebar set: every page has a distinct silhouette) ---

pub const MIXER: IconName = IconName::SlidersVertical;
pub const PAD_GRID: IconName = IconName::Grid2x2;
pub const TAPE_REEL: IconName = IconName::Disc3;
pub const EQ_BANDS: IconName = IconName::AudioWaveform;
pub const ROUTING: IconName = IconName::Split;
pub const GEAR: IconName = IconName::Settings;
pub const LAYOUT_VERTICAL: IconName = IconName::Columns3;
pub const LAYOUT_HORIZONTAL: IconName = IconName::Rows3;
pub const MENU: IconName = IconName::Menu;
pub const LAYOUT_MATRIX: IconName = IconName::LayoutGrid;
pub const MINI_WINDOW: IconName = IconName::PictureInPicture2;
pub const PLUG: IconName = IconName::Plug;
pub const PLAY: IconName = IconName::Play;
pub const ARROW_UP: IconName = IconName::ArrowUp;
pub const ARROW_DOWN: IconName = IconName::ArrowDown;
pub const REFRESH: IconName = IconName::RefreshCw;
pub const SEARCH: IconName = IconName::Search;
pub const PENCIL: IconName = IconName::Pencil;

// --- Utility & window-control glyphs ---

pub const LINK: IconName = IconName::Link;
pub const UNLINK: IconName = IconName::Unlink;
pub const VOLUME: IconName = IconName::Volume2;
pub const VOLUME_MUTED: IconName = IconName::VolumeX;
pub const RECORD_DOT: IconName = IconName::CircleDot;
pub const STOP_SQUARE: IconName = IconName::Square;
pub const FOLDER: IconName = IconName::Folder;
pub const DOWNLOAD: IconName = IconName::Download;
pub const UPLOAD: IconName = IconName::Upload;
pub const EYE: IconName = IconName::Eye;
pub const EYE_OFF: IconName = IconName::EyeOff;
pub const PLUS: IconName = IconName::Plus;
pub const TRASH: IconName = IconName::Trash;
pub const CHEVRON_DOWN: IconName = IconName::ChevronDown;
pub const CHEVRON_LEFT: IconName = IconName::ChevronLeft;
pub const CHEVRON_RIGHT: IconName = IconName::ChevronRight;
pub const CHECK: IconName = IconName::Check;
pub const COFFEE: IconName = IconName::Coffee;
pub const EXTERNAL_LINK: IconName = IconName::ExternalLink;
pub const HEART: IconName = IconName::Heart;
pub const HELP_CIRCLE: IconName = IconName::CircleQuestionMark;
pub const SUN: IconName = IconName::Sun;
pub const MOON: IconName = IconName::Moon;
pub const MORE: IconName = IconName::Ellipsis;
pub const GRIP_VERTICAL: IconName = IconName::GripVertical;
pub const WIN_MIN: IconName = IconName::Minus;
pub const WIN_MAX: IconName = IconName::Square;
pub const WIN_RESTORE: IconName = IconName::Copy;
pub const WIN_CLOSE: IconName = IconName::X;

// `AppIcons`: asset source holding exactly the Lucide SVGs AudTato renders (borrowed statics).
gpui::assets::icon_assets!(
    pub AppIcons,
    [
        Activity,
        ArrowDown,
        ArrowUp,
        AudioLines,
        AudioWaveform,
        ChartNoAxesColumn,
        Check,
        ChevronDown,
        ChevronLeft,
        ChevronRight,
        CircleDot,
        CircleQuestionMark,
        Coffee,
        Columns3,
        Copy,
        Disc3,
        Download,
        Ear,
        Ellipsis,
        ExternalLink,
        Eye,
        EyeOff,
        Folder,
        Gamepad2,
        Globe,
        Grid2x2,
        GripVertical,
        Headphones,
        Heart,
        LayoutGrid,
        Link,
        Menu,
        Mic,
        Minus,
        MonitorSpeaker,
        Moon,
        Music,
        Pencil,
        PictureInPicture2,
        Play,
        Plug,
        Plus,
        Radio,
        RefreshCw,
        Rows3,
        Search,
        Settings,
        ShieldCheck,
        SlidersHorizontal,
        SlidersVertical,
        Sparkles,
        Speaker,
        Split,
        Square,
        Sun,
        Trash,
        TriangleAlert,
        Unlink,
        Upload,
        Volume2,
        VolumeX,
        X,
    ]
);

/// Tinted, fixed-size Lucide icon. GPUI draws SVGs as alpha masks colored by `text_color`.
pub fn icon(name: IconName, size: f32, color: Hsla) -> Svg {
    svg()
        .path(name.path())
        .size(px(size))
        .text_color(color)
        .flex_none()
}

/// Approved "Horizon Cut" dual-color AudTato brand badge: 7 flat-bottomed precision bars
/// sliced along a subtle horizon line (6 `text_primary` bars + signature accent peak bar) on a
/// matte elevated tile with a 1px border (no gradient, no glow).
pub fn brand_mark(size_px: f32, p: &Palette) -> Div {
    let radius = (size_px * 0.24).clamp(5.0, 11.0);
    let accent = p.accent;
    let (ink, horizon) = (p.text_primary, alpha(p.text_primary, 0.30));
    div()
        .flex_none()
        .size(px(size_px))
        .rounded(px(radius))
        .bg(p.bg_elevated)
        .border_1()
        .border_color(p.border_default)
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
    use gpui::AssetSource;

    const ALL: [IconName; 64] = [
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
        MIXER,
        PAD_GRID,
        TAPE_REEL,
        EQ_BANDS,
        ROUTING,
        GEAR,
        LAYOUT_VERTICAL,
        LAYOUT_HORIZONTAL,
        LAYOUT_MATRIX,
        MENU,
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
        DOWNLOAD,
        UPLOAD,
        EYE,
        EYE_OFF,
        PLUS,
        TRASH,
        CHEVRON_DOWN,
        CHEVRON_LEFT,
        CHEVRON_RIGHT,
        CHECK,
        COFFEE,
        EXTERNAL_LINK,
        HEART,
        HELP_CIRCLE,
        SUN,
        MOON,
        MORE,
        GRIP_VERTICAL,
        WIN_MIN,
        WIN_MAX,
        WIN_RESTORE,
        WIN_CLOSE,
    ];

    #[test]
    fn every_icon_is_an_embedded_pure_stroke_lucide_svg() {
        for name in ALL {
            let bytes = AppIcons
                .load(&name.path())
                .expect("asset load")
                .unwrap_or_else(|| panic!("{name:?} is not listed in AppIcons"));
            let text = std::str::from_utf8(&bytes).expect("utf8");
            assert!(text.contains(r#"fill="none""#), "{name:?}");
            assert!(text.contains(r#"stroke-width="2""#), "{name:?}");
            assert!(text.contains(r#"stroke-linecap="round""#), "{name:?}");
            assert!(
                !text.contains("fill-opacity"),
                "{name:?} has a duotone blob"
            );
            assert!(
                !text.contains(r#"fill="currentColor""#),
                "{name:?} has a solid fill"
            );
        }
        assert!(AppIcons
            .load("icons/not-bundled.svg")
            .expect("load")
            .is_none());
    }
}
