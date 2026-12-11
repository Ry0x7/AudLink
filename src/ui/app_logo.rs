//! Real Windows `.exe` icon extraction into cached `Arc<gpui::RenderImage>` textures,
//! process path / window-title lookup, and fallback studio badges.
//!
//! `crate::system::app_icons::extract_exe_icon_bgra` returns 64×64 top-down straight-alpha BGRA,
//! which matches GPUI's internal `RenderImage` pixel layout (`DXGI_FORMAT_B8G8R8A8_UNORM` with
//! straight-alpha blending), so pixels are wrapped in `image::Frame` without an R↔B swap.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use gpui::{
    div, img, linear_color_stop, linear_gradient, prelude::*, px, Div, FontWeight, RenderImage,
};
use image::{Frame, RgbaImage};
use parking_lot::RwLock;

use crate::audio::app_discovery::{display_name, process_stem, resolve_pid, snapshot_processes};
use crate::domain::models::{AudioSource, ChannelKind, ChannelState};
use crate::system::app_icons::{extract_exe_icon_bgra, ExtractedIcon};
use crate::ui::channel_strip::kind_badge;
use crate::ui::theme::{alpha, Palette};

type RenderCache = RwLock<HashMap<String, Option<Arc<RenderImage>>>>;

static RENDER_CACHE: LazyLock<RenderCache> = LazyLock::new(Default::default);
static PROCESS_PATH_CACHE: LazyLock<RwLock<HashMap<String, Option<PathBuf>>>> =
    LazyLock::new(Default::default);

/// Converts a 64×64 (or any valid) top-down BGRA icon buffer directly into a `gpui::RenderImage`.
pub fn bgra_icon_to_render_image(icon: &ExtractedIcon) -> Option<Arc<RenderImage>> {
    if icon.width == 0 || icon.height == 0 {
        return None;
    }
    let expected = (icon.width as usize)
        .checked_mul(icon.height as usize)?
        .checked_mul(4)?;
    if icon.bgra.len() != expected {
        return None;
    }
    let buf = RgbaImage::from_raw(icon.width, icon.height, icon.bgra.clone())?;
    Some(Arc::new(RenderImage::new([Frame::new(buf)])))
}

/// Loads (or returns cached) `RenderImage` for an executable path on disk.
pub fn render_image_for_exe(exe_path: &Path) -> Option<Arc<RenderImage>> {
    let key = exe_path.to_string_lossy().to_lowercase();
    if let Some(hit) = RENDER_CACHE.read().get(&key) {
        return hit.clone();
    }
    let rendered = extract_exe_icon_bgra(exe_path).and_then(|ic| bgra_icon_to_render_image(&ic));
    RENDER_CACHE.write().insert(key, rendered.clone());
    rendered
}

/// Resolves `(process_name, pid)` to a cached `RenderImage` when the process executable can be located.
pub fn render_image_for_process(process_name: &str, pid: Option<u32>) -> Option<Arc<RenderImage>> {
    let stem = process_stem(process_name);
    if stem.is_empty() {
        return None;
    }
    if let Some(hit) = PROCESS_PATH_CACHE.read().get(&stem).cloned() {
        return hit.and_then(|path| render_image_for_exe(&path));
    }
    let exe_path = resolve_process_exe_path(process_name, pid);
    PROCESS_PATH_CACHE.write().insert(stem, exe_path.clone());
    exe_path.and_then(|path| render_image_for_exe(&path))
}

/// Drops cached misses so newly launched apps resolve their `.exe` icons on the next app scan.
pub(crate) fn clear_negative_process_cache() {
    PROCESS_PATH_CACHE.write().retain(|_, v| v.is_some());
}

/// Resolves the full `.exe` path of a running (or known) process without touching COM.
pub fn resolve_process_exe_path(process_name: &str, pid_hint: Option<u32>) -> Option<PathBuf> {
    let trimmed = process_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let direct = Path::new(trimmed);
    if direct.is_absolute() && direct.is_file() {
        return Some(direct.to_path_buf());
    }

    let procs = snapshot_processes();
    let target_pid = resolve_pid(&procs, trimmed, pid_hint).or(pid_hint)?;
    query_pid_image_path(target_pid)
}

#[cfg(windows)]
fn query_pid_image_path(pid: u32) -> Option<PathBuf> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if pid <= 4 {
        return None;
    }
    // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION` is read-only and closed below.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        ok.then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

#[cfg(not(windows))]
fn query_pid_image_path(_pid: u32) -> Option<PathBuf> {
    None
}

/// Collects a snapshot of `pid -> main visible window title` across top-level windows (no COM).
#[cfg(windows)]
pub fn snapshot_window_titles() -> HashMap<u32, String> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
        IsWindowVisible,
    };

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to our stack `HashMap<u32, String>` for the duration of `EnumWindows`.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                return BOOL(1);
            }
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return BOOL(1);
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 {
                return BOOL(1);
            }
            let map = &mut *(lparam.0 as *mut HashMap<u32, String>);
            if map.contains_key(&pid) {
                return BOOL(1);
            }
            let mut buf = vec![0u16; (len as usize) + 1];
            let read = GetWindowTextW(hwnd, &mut buf);
            if read > 0 {
                let title = String::from_utf16_lossy(&buf[..read as usize])
                    .trim()
                    .to_owned();
                if !title.is_empty() && title != "Program Manager" {
                    map.insert(pid, title);
                }
            }
            BOOL(1)
        }
    }

    let mut titles = HashMap::new();
    // SAFETY: synchronous callback only mutates `titles` on this thread.
    unsafe {
        let ptr = std::ptr::from_mut(&mut titles) as isize;
        let _ = EnumWindows(Some(visit), LPARAM(ptr));
    }
    titles
}

#[cfg(not(windows))]
pub fn snapshot_window_titles() -> HashMap<u32, String> {
    HashMap::new()
}

/// Renders a real 64×64 extracted `.exe` icon inside an elevated glass squircle badge,
/// falling back to a crisp monogram badge when no executable icon is available.
pub fn app_icon_badge(process_name: &str, pid: Option<u32>, size: f32, p: &Palette) -> Div {
    let radius = (size * 0.28).clamp(6.0, 10.0);
    if let Some(render_img) = render_image_for_process(process_name, pid) {
        let inner = (size * 0.78).round().max(14.0);
        let glass = linear_gradient(
            180.0,
            linear_color_stop(p.hover, 0.0),
            linear_color_stop(p.elevated, 1.0),
        );
        return div()
            .flex_none()
            .size(px(size))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(radius))
            .bg(glass)
            .border_1()
            .border_color(p.hairline)
            .shadow_xs()
            .child(
                img(render_img)
                    .size(px(inner))
                    .rounded(px((radius - 2.0).clamp(3.0, 8.0))),
            );
    }

    let label = display_name(process_name);
    let initial = label
        .chars()
        .next()
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "A".to_owned());
    div()
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(radius))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(alpha(p.blue, 0.22), 0.0),
            linear_color_stop(alpha(p.blue, 0.12), 1.0),
        ))
        .border_1()
        .border_color(alpha(p.blue, 0.34))
        .shadow_xs()
        .text_size(px((size * 0.42).round()))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(p.blue)
        .child(initial)
}

/// Renders an extracted `.exe` app logo when `ch.source` is `AudioSource::Application`,
/// or the channel's bespoke studio glyph badge otherwise.
pub fn channel_avatar(ch: &ChannelState, size: f32, p: &Palette) -> Div {
    match &ch.source {
        AudioSource::Application {
            process_name, pid, ..
        } => app_icon_badge(process_name, *pid, size, p),
        _ => kind_badge(ch.kind, size, p),
    }
}

/// Infers a matching studio `ChannelKind` when creating a channel directly from a running app.
pub fn infer_kind_for_process(process_name: &str) -> ChannelKind {
    crate::domain::models::infer_channel_kind_for_app(process_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_render_image_preserves_pixel_order_without_rb_swap() {
        // Distinct B=10, G=20, R=30, A=255 pixel across a 2×2 test icon.
        let mut bgra = Vec::with_capacity(16);
        for _ in 0..4 {
            bgra.extend_from_slice(&[10, 20, 30, 255]);
        }
        let icon = ExtractedIcon {
            width: 2,
            height: 2,
            bgra: bgra.clone(),
        };
        let img = bgra_icon_to_render_image(&icon).expect("valid 2x2 BGRA frame");
        assert_eq!(img.as_bytes(0), Some(bgra.as_slice()));

        // 64×64 Wave 7A HD icons wrap cleanly without swapping bytes.
        let hd = ExtractedIcon {
            width: 64,
            height: 64,
            bgra: vec![0x80; 64 * 64 * 4],
        };
        assert_eq!(
            bgra_icon_to_render_image(&hd).and_then(|im| im.as_bytes(0).map(|b| b.len())),
            Some(64 * 64 * 4)
        );

        // Malformed byte length fails safely to `None`.
        let bad = ExtractedIcon {
            width: 32,
            height: 32,
            bgra: vec![0; 12],
        };
        assert!(bgra_icon_to_render_image(&bad).is_none());
    }

    #[test]
    fn process_kind_inference_maps_common_apps() {
        assert_eq!(
            infer_kind_for_process("Discord.exe"),
            ChannelKind::VoiceChat
        );
        assert_eq!(infer_kind_for_process("Spotify.exe"), ChannelKind::Music);
        assert_eq!(infer_kind_for_process("chrome.exe"), ChannelKind::Browser);
        assert_eq!(
            infer_kind_for_process("VALORANT-Win64-Shipping.exe"),
            ChannelKind::Game
        );
    }
}
