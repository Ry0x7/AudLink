//! System tray: event-driven `tray-icon` integration (no polling, no timers).
//!
//! Menu and tray-click events are delivered by `tray-icon`'s global handlers, which run on the
//! thread owning the Win32 message loop; the supplied callback must therefore be cheap and
//! non-blocking (e.g. forward over a channel). The handle must be created and dropped on the
//! UI thread (the tray window's owner).

/// Actions requested from the tray menu or icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    ShowHide,
    ToggleMicMute,
    ToggleAudition,
    Quit,
}

const ICON_PX: u32 = 32;
const BG_FILL: [f32; 3] = [0x10 as f32, 0x13 as f32, 0x19 as f32];
const BORDER: [f32; 3] = [0x2B as f32, 0x31 as f32, 0x3E as f32];
const WHITE: [f32; 3] = [255.0, 255.0, 255.0];
const BAR_WHITE: [f32; 3] = [0xF2 as f32, 0xF5 as f32, 0xFA as f32];
const PEAK_BLUE: [f32; 3] = [0x0A as f32, 0x84 as f32, 0xFF as f32];

// Option A · Horizon Cut geometry on the canonical 128x128 grid (matches assets/audiorist.svg).
const BARS: [(f32, f32, f32, [f32; 3], f32); 7] = [
    (24.0, 32.0, 62.0, BAR_WHITE, 0.72),
    (36.0, 44.0, 48.0, BAR_WHITE, 0.86),
    (48.0, 56.0, 34.0, BAR_WHITE, 1.00),
    (60.0, 68.0, 22.0, PEAK_BLUE, 1.00),
    (72.0, 80.0, 40.0, BAR_WHITE, 1.00),
    (84.0, 92.0, 52.0, BAR_WHITE, 0.86),
    (96.0, 104.0, 64.0, BAR_WHITE, 0.72),
];

// Clipped reflection ticks below the cut at y=83: (x0, x1, y_bot, rgb, alpha).
const TICKS: [(f32, f32, f32, [f32; 3], f32); 3] = [
    (48.0, 56.0, 87.0, BAR_WHITE, 0.14),
    (60.0, 68.0, 89.0, PEAK_BLUE, 0.32),
    (72.0, 80.0, 87.0, BAR_WHITE, 0.14),
];

fn in_rounded_rect(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> bool {
    if x < x0 || x > x1 || y < y0 || y > y1 {
        return false;
    }
    let dx = x - x.clamp(x0 + r, x1 - r);
    let dy = y - y.clamp(y0 + r, y1 - r);
    dx * dx + dy * dy <= r * r
}

fn in_top_rounded_bar(x: f32, y: f32, x0: f32, x1: f32, y_top: f32, y_bot: f32, r: f32) -> bool {
    if x < x0 || x > x1 || y < y_top || y > y_bot {
        return false;
    }
    if y >= y_top + r {
        return true;
    }
    let dx = x - x.clamp(x0 + r, x1 - r);
    let dy = y - (y_top + r);
    dx * dx + dy * dy <= r * r
}

fn in_bottom_rounded_bar(x: f32, y: f32, x0: f32, x1: f32, y_top: f32, y_bot: f32, r: f32) -> bool {
    if x < x0 || x > x1 || y < y_top || y > y_bot {
        return false;
    }
    if y <= y_bot - r {
        return true;
    }
    let dx = x - x.clamp(x0 + r, x1 - r);
    let dy = y - (y_bot - r);
    dx * dx + dy * dy <= r * r
}

fn blend_over(dst: &mut [f32; 4], src: [f32; 3], a: f32) {
    let inv = 1.0 - a;
    dst[0] = src[0] * a + dst[0] * inv;
    dst[1] = src[1] * a + dst[1] * inv;
    dst[2] = src[2] * a + dst[2] * inv;
    dst[3] = a + dst[3] * inv;
}

/// Evaluates Option A · Horizon Cut at `(x, y)` on the 128x128 grid (premultiplied RGBA).
fn sample_icon(x: f32, y: f32) -> [f32; 4] {
    if !in_rounded_rect(x, y, 1.0, 1.0, 127.0, 127.0, 29.0) {
        return [0.0; 4];
    }
    if !in_rounded_rect(x, y, 3.0, 3.0, 125.0, 125.0, 27.0) {
        return [BORDER[0], BORDER[1], BORDER[2], 1.0];
    }
    let mut px = [BG_FILL[0], BG_FILL[1], BG_FILL[2], 1.0];
    if !in_rounded_rect(x, y, 4.0, 4.0, 124.0, 124.0, 26.0) {
        blend_over(&mut px, WHITE, 0.06);
    }
    if in_rounded_rect(x, y, 20.0, 78.0, 108.0, 80.0, 1.0) {
        blend_over(&mut px, WHITE, 0.16);
    }
    if (22.0..=76.0).contains(&y) && (24.0..=104.0).contains(&x) {
        for &(x0, x1, y_top, rgb, a) in &BARS {
            if in_top_rounded_bar(x, y, x0, x1, y_top, 76.0, 4.0) {
                blend_over(&mut px, rgb, a);
                break;
            }
        }
    }
    if (83.0..=89.0).contains(&y) && (48.0..=80.0).contains(&x) {
        for &(x0, x1, y_bot, rgb, a) in &TICKS {
            if in_bottom_rounded_bar(x, y, x0, x1, 83.0, y_bot, 2.0) {
                blend_over(&mut px, rgb, a);
                break;
            }
        }
    }
    px
}

/// Procedurally drawn 32x32 RGBA app icon: Option A · Horizon Cut (4x4 supersampled).
pub fn app_icon_rgba() -> Vec<u8> {
    const N: u32 = 4;
    let scale = 128.0 / ICON_PX as f32;
    let inv = 1.0 / (N * N) as f32;

    let mut rgba = Vec::with_capacity((ICON_PX * ICON_PX * 4) as usize);
    for py in 0..ICON_PX {
        for px in 0..ICON_PX {
            let mut acc = [0.0f32; 4];
            for sy in 0..N {
                let y = (py as f32 + (sy as f32 + 0.5) / N as f32) * scale;
                for sx in 0..N {
                    let x = (px as f32 + (sx as f32 + 0.5) / N as f32) * scale;
                    let s = sample_icon(x, y);
                    for (a, v) in acc.iter_mut().zip(s) {
                        *a += v;
                    }
                }
            }
            let alpha = acc[3] * inv;
            let (r, g, b, a) = if alpha > 1e-6 {
                let unpremul = inv / alpha;
                (
                    (acc[0] * unpremul).round().clamp(0.0, 255.0) as u8,
                    (acc[1] * unpremul).round().clamp(0.0, 255.0) as u8,
                    (acc[2] * unpremul).round().clamp(0.0, 255.0) as u8,
                    (alpha * 255.0).round().clamp(0.0, 255.0) as u8,
                )
            } else {
                (0, 0, 0, 0)
            };
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    rgba
}

#[cfg(windows)]
pub use imp::SystemTrayHandle;

#[cfg(windows)]
mod imp {
    use std::sync::Arc;

    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{
        Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    };

    use super::{app_icon_rgba, TrayCommand, ICON_PX};
    use crate::error::{AudioristError, Result};

    /// Keeps the tray icon alive; dropping it removes the icon from the notification area.
    pub struct SystemTrayHandle {
        _tray: TrayIcon,
    }

    impl SystemTrayHandle {
        /// Creates the tray icon + context menu and routes events to `on_command`.
        /// Must be called on the thread that runs the Win32 message loop.
        pub fn new(on_command: impl Fn(TrayCommand) + Send + Sync + 'static) -> Result<Self> {
            let internal = |what: &str, e: &dyn std::fmt::Display| {
                AudioristError::Internal(format!("system tray: {what}: {e}"))
            };
            let show = MenuItem::new("Show / Hide Audiorist", true, None);
            let mic = MenuItem::new("Toggle Mic Mute", true, None);
            let audition = MenuItem::new("Toggle Audition", true, None);
            let quit = MenuItem::new("Quit", true, None);
            let menu = Menu::new();
            menu.append_items(&[
                &show,
                &mic,
                &audition,
                &PredefinedMenuItem::separator(),
                &quit,
            ])
            .map_err(|e| internal("menu", &e))?;

            let ids = [
                (show.id().clone(), TrayCommand::ShowHide),
                (mic.id().clone(), TrayCommand::ToggleMicMute),
                (audition.id().clone(), TrayCommand::ToggleAudition),
                (quit.id().clone(), TrayCommand::Quit),
            ];
            let on_command = Arc::new(on_command);
            let menu_cb = on_command.clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
                if let Some((_, cmd)) = ids.iter().find(|(id, _)| *id == event.id) {
                    menu_cb(*cmd);
                }
            })));
            // `tray-icon` stores this handler in a `OnceLock`: the first registration wins.
            TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    on_command(TrayCommand::ShowHide);
                }
            }));

            let icon = Icon::from_rgba(app_icon_rgba(), ICON_PX, ICON_PX)
                .map_err(|e| internal("icon", &e))?;
            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip("Audiorist")
                .with_icon(icon)
                .build()
                .map_err(|e| internal("build", &e))?;
            Ok(Self { _tray: tray })
        }
    }

    impl Drop for SystemTrayHandle {
        fn drop(&mut self) {
            MenuEvent::set_event_handler(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_is_32x32_rgba_with_transparent_corners_and_visible_bars() {
        let px = app_icon_rgba();
        assert_eq!(px.len(), 32 * 32 * 4);
        assert_eq!(px[3], 0, "corner must be transparent");
        // Bar 4 (#0A84FF peak): x=60..68, y=22..76 -> pixel (16, 12) = (64..68, 48..52).
        let peak = (12 * 32 + 16) * 4;
        assert_eq!(
            &px[peak..peak + 4],
            &[0x0A, 0x84, 0xFF, 255],
            "centre peak bar is #0A84FF"
        );
        // Bar 3 (#F2F5FA 100%): x=48..56, y=34..76 -> pixel (13, 14) = (52..56, 56..60).
        let bar3 = (14 * 32 + 13) * 4;
        assert_eq!(&px[bar3..bar3 + 4], &[0xF2, 0xF5, 0xFA, 255]);
        // Horizon cut line at y=78..80 sits in pixel row 19 (y=76..80), brighter than #101319 bg.
        let cut = (19 * 32 + 16) * 4;
        assert_eq!(px[cut + 3], 255);
        assert!(px[cut] > 0x10, "horizon cut line must be visible");
    }
}
