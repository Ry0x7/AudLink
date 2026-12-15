//! High-resolution Windows `.exe` icon extraction into 64x64 top-down BGRA pixel buffers.
//!
//! Queries the Windows Shell `SHIL_JUMBO` (256x256) / `SHIL_EXTRALARGE` (48x48) image list on an
//! isolated COM helper thread (never modifying the caller thread's COM apartment), falling back to
//! `ExtractIconExW`, and resamples with alpha-weighted area-box/bilinear filtering to avoid dark
//! edge fringing. Every GDI/COM handle is released via RAII guards.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use parking_lot::RwLock;

pub const ICON_SIZE: u32 = 64;

/// A decoded icon: top-down, straight-alpha BGRA, `width * height * 4` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedIcon {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

type IconCache = RwLock<HashMap<String, Option<Arc<ExtractedIcon>>>>;

/// Keyed by lowercased exe path; failures are cached too so they are not retried.
static CACHE: LazyLock<IconCache> = LazyLock::new(Default::default);

/// Extracts (or returns the cached) 64x64 icon of an executable; `None` when it has none.
pub fn extract_exe_icon_bgra(exe_path: impl AsRef<Path>) -> Option<Arc<ExtractedIcon>> {
    let key = exe_path.as_ref().to_string_lossy().to_lowercase();
    if let Some(hit) = CACHE.read().get(&key) {
        return hit.clone();
    }
    let icon = platform::extract(exe_path.as_ref()).map(Arc::new);
    CACHE.write().insert(key, icon.clone());
    icon
}

/// Alpha-aware premultiplied area-box (downscale) / bilinear (upscale) resample to `ICON_SIZE`².
/// Weighting RGB by pixel alpha prevents dark edge fringing against transparent backgrounds.
#[cfg_attr(not(windows), allow(dead_code))]
fn resize_to_icon_size(src: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (w, h, n) = (w as usize, h as usize, ICON_SIZE as usize);
    let mut out = vec![0u8; n * n * 4];
    if w == 0 || h == 0 || src.len() < w * h * 4 {
        return out;
    }

    if w >= n && h >= n {
        let scale_x = w as f32 / n as f32;
        let scale_y = h as f32 / n as f32;
        for dy in 0..n {
            let sy0 = dy as f32 * scale_y;
            let sy1 = (dy + 1) as f32 * scale_y;
            let iy0 = (sy0.floor() as usize).min(h - 1);
            let iy1 = (sy1.ceil() as usize).clamp(iy0 + 1, h);
            for dx in 0..n {
                let sx0 = dx as f32 * scale_x;
                let sx1 = (dx + 1) as f32 * scale_x;
                let ix0 = (sx0.floor() as usize).min(w - 1);
                let ix1 = (sx1.ceil() as usize).clamp(ix0 + 1, w);

                let (mut sb, mut sg, mut sr, mut sa, mut scw, mut sarea) =
                    (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
                for iy in iy0..iy1 {
                    let wy = (sy1.min((iy + 1) as f32) - sy0.max(iy as f32)).max(0.0);
                    let row = iy * w;
                    for ix in ix0..ix1 {
                        let wx = (sx1.min((ix + 1) as f32) - sx0.max(ix as f32)).max(0.0);
                        let area = wx * wy;
                        let i = (row + ix) * 4;
                        let a = f32::from(src[i + 3]) / 255.0;
                        let cw = area * a;
                        sb += f32::from(src[i]) * cw;
                        sg += f32::from(src[i + 1]) * cw;
                        sr += f32::from(src[i + 2]) * cw;
                        sa += a * area;
                        scw += cw;
                        sarea += area;
                    }
                }
                let o = (dy * n + dx) * 4;
                if sarea > 1e-6 {
                    out[o + 3] = (sa / sarea * 255.0).round().clamp(0.0, 255.0) as u8;
                }
                if scw > 1e-6 {
                    out[o] = (sb / scw).round().clamp(0.0, 255.0) as u8;
                    out[o + 1] = (sg / scw).round().clamp(0.0, 255.0) as u8;
                    out[o + 2] = (sr / scw).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    } else {
        let ratio_x = w as f32 / n as f32;
        let ratio_y = h as f32 / n as f32;
        let max_x = (w - 1) as f32;
        let max_y = (h - 1) as f32;
        for dy in 0..n {
            let sy = ((dy as f32 + 0.5) * ratio_y - 0.5).clamp(0.0, max_y);
            let y0 = sy.floor() as usize;
            let y1 = (y0 + 1).min(h - 1);
            let fy = sy - y0 as f32;
            for dx in 0..n {
                let sx = ((dx as f32 + 0.5) * ratio_x - 0.5).clamp(0.0, max_x);
                let x0 = sx.floor() as usize;
                let x1 = (x0 + 1).min(w - 1);
                let fx = sx - x0 as f32;

                let samples = [
                    ((y0 * w + x0) * 4, (1.0 - fx) * (1.0 - fy)),
                    ((y0 * w + x1) * 4, fx * (1.0 - fy)),
                    ((y1 * w + x0) * 4, (1.0 - fx) * fy),
                    ((y1 * w + x1) * 4, fx * fy),
                ];
                let (mut sb, mut sg, mut sr, mut sa, mut scw) =
                    (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32);
                for (idx, wt) in samples {
                    let a = f32::from(src[idx + 3]) / 255.0;
                    let cw = wt * a;
                    sb += f32::from(src[idx]) * cw;
                    sg += f32::from(src[idx + 1]) * cw;
                    sr += f32::from(src[idx + 2]) * cw;
                    sa += a * wt;
                    scw += cw;
                }
                let o = (dy * n + dx) * 4;
                out[o + 3] = (sa * 255.0).round().clamp(0.0, 255.0) as u8;
                if scw > 1e-6 {
                    out[o] = (sb / scw).round().clamp(0.0, 255.0) as u8;
                    out[o + 1] = (sg / scw).round().clamp(0.0, 255.0) as u8;
                    out[o + 2] = (sr / scw).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
    out
}

#[cfg(windows)]
mod platform {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC,
    };
    use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
    use windows::Win32::UI::Shell::{
        ExtractIconExW, SHGetFileInfoW, SHGetImageList, SHFILEINFOW, SHGFI_SYSICONINDEX,
        SHIL_EXTRALARGE, SHIL_JUMBO,
    };
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};

    use super::{resize_to_icon_size, ExtractedIcon, ICON_SIZE};

    struct Icon(HICON);
    impl Drop for Icon {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: handle came from `IImageList::GetIcon` or `ExtractIconExW`, destroyed once.
                unsafe {
                    let _ = DestroyIcon(self.0);
                }
            }
        }
    }

    struct Bitmap(HBITMAP);
    impl Drop for Bitmap {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: bitmap handle returned by `GetIconInfo`, deleted exactly once.
                unsafe {
                    let _ = DeleteObject(self.0.into());
                }
            }
        }
    }

    struct ScreenDc(HDC);
    impl Drop for ScreenDc {
        fn drop(&mut self) {
            // SAFETY: DC from `GetDC(None)`, released exactly once.
            unsafe {
                ReleaseDC(None, self.0);
            }
        }
    }

    struct ComStaGuard(bool);
    impl ComStaGuard {
        fn init() -> Self {
            // SAFETY: balanced with `CoUninitialize` on drop when initialization succeeds.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self(hr.is_ok())
        }
    }
    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: matches a successful `CoInitializeEx` on this worker thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// Reads a bitmap as top-down 32bpp BGRA at its native size.
    fn read_bgra(dc: &ScreenDc, bmp: &Bitmap) -> Option<(Vec<u8>, u32, u32)> {
        let mut info = BITMAP::default();
        // SAFETY: `info` is a writable BITMAP and the size matches.
        let got = unsafe {
            GetObjectW(
                bmp.0.into(),
                size_of::<BITMAP>() as i32,
                Some(std::ptr::from_mut(&mut info).cast()),
            )
        };
        let (w, h) = (info.bmWidth, info.bmHeight);
        if got == 0 || !(1..=1024).contains(&w) || !(1..=1024).contains(&h) {
            return None;
        }
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // negative = top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        // SAFETY: `pixels` holds exactly `w*h*4` bytes for `h` scanlines of 32bpp data.
        let lines = unsafe {
            GetDIBits(
                dc.0,
                bmp.0,
                0,
                h as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut header,
                DIB_RGB_COLORS,
            )
        };
        (lines == h).then_some((pixels, w as u32, h as u32))
    }

    /// Decodes a live `HICON` to native-size top-down straight-alpha BGRA.
    fn decode_hicon_raw(icon: &Icon) -> Option<(Vec<u8>, u32, u32)> {
        let mut info = ICONINFO::default();
        // SAFETY: `icon.0` is a live icon handle; `info` is a valid out pointer.
        unsafe { GetIconInfo(icon.0, &mut info) }.ok()?;
        let (color, mask) = (Bitmap(info.hbmColor), Bitmap(info.hbmMask));
        if color.0.is_invalid() {
            return None;
        }
        // SAFETY: a null window handle yields the screen DC.
        let dc = ScreenDc(unsafe { GetDC(None) });
        let (mut bgra, w, h) = read_bgra(&dc, &color)?;

        // Legacy icons carry no alpha channel: derive it from the AND mask.
        if bgra.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
            let mask_px = read_bgra(&dc, &mask).filter(|(_, mw, mh)| (*mw, *mh) == (w, h));
            for (i, px) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let opaque = mask_px.as_ref().is_none_or(|(m, ..)| m[i * 4] == 0);
                px[3] = if opaque { 255 } else { 0 };
            }
        }
        Some((bgra, w, h))
    }

    /// Detects `SHIL_JUMBO` 256x256 sheets that place a legacy 32x32/48x48 icon in the top-left corner.
    fn is_jumbo_top_left_padded(bgra: &[u8], w: u32, h: u32) -> bool {
        if w < 128 || h < 128 {
            return false;
        }
        let (mut max_x, mut max_y, mut visible) = (0u32, 0u32, 0usize);
        for y in 0..h {
            let row = (y * w) as usize;
            for x in 0..w {
                if bgra[(row + x as usize) * 4 + 3] > 8 {
                    visible += 1;
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                }
            }
        }
        visible == 0 || (max_x < w / 2 && max_y < h / 2)
    }

    fn finalize_icon(bgra: Vec<u8>, w: u32, h: u32) -> ExtractedIcon {
        let bgra = if (w, h) == (ICON_SIZE, ICON_SIZE) {
            bgra
        } else {
            resize_to_icon_size(&bgra, w, h)
        };
        ExtractedIcon {
            width: ICON_SIZE,
            height: ICON_SIZE,
            bgra,
        }
    }

    /// Queries Windows Shell Jumbo (256px) -> ExtraLarge (48px) image lists on an isolated helper
    /// thread so COM apartment state on the caller thread (e.g. GPUI UI thread) is never touched.
    fn extract_via_shell(wide: Vec<u16>) -> Option<ExtractedIcon> {
        std::thread::Builder::new()
            .name("audiorist-icon-extract".to_owned())
            .spawn(move || {
                let _com = ComStaGuard::init();
                let mut sfi = SHFILEINFOW::default();
                // SAFETY: `wide` is NUL-terminated and `sfi` has matching `cbFileInfo`.
                let ok = unsafe {
                    SHGetFileInfoW(
                        PCWSTR(wide.as_ptr()),
                        FILE_FLAGS_AND_ATTRIBUTES(0),
                        Some(&mut sfi),
                        size_of::<SHFILEINFOW>() as u32,
                        SHGFI_SYSICONINDEX,
                    )
                };
                if ok == 0 {
                    return None;
                }
                for shil in [SHIL_JUMBO, SHIL_EXTRALARGE] {
                    // SAFETY: COM STA is initialized on this helper thread; `shil` is a valid constant.
                    let Ok(list) = (unsafe { SHGetImageList::<IImageList>(shil as i32) }) else {
                        continue;
                    };
                    // SAFETY: `sfi.iIcon` came from `SHGetFileInfoW`; returned `HICON` is owned by `Icon`.
                    let Ok(hicon) = (unsafe { list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0) }) else {
                        continue;
                    };
                    if hicon.is_invalid() {
                        continue;
                    }
                    let icon = Icon(hicon);
                    let Some((bgra, w, h)) = decode_hicon_raw(&icon) else {
                        continue;
                    };
                    if shil == SHIL_JUMBO && is_jumbo_top_left_padded(&bgra, w, h) {
                        continue;
                    }
                    return Some(finalize_icon(bgra, w, h));
                }
                None
            })
            .ok()?
            .join()
            .ok()
            .flatten()
    }

    fn extract_via_extract_icon_ex(wide: &[u16]) -> Option<ExtractedIcon> {
        let mut large = HICON::default();
        // SAFETY: NUL-terminated path; `large` is a valid out pointer for one icon.
        let count = unsafe { ExtractIconExW(PCWSTR(wide.as_ptr()), 0, Some(&mut large), None, 1) };
        if count == 0 || large.is_invalid() {
            return None;
        }
        let icon = Icon(large);
        let (bgra, w, h) = decode_hicon_raw(&icon)?;
        Some(finalize_icon(bgra, w, h))
    }

    pub fn extract(path: &Path) -> Option<ExtractedIcon> {
        if !path.is_file() {
            return None;
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        extract_via_shell(wide.clone()).or_else(|| extract_via_extract_icon_ex(&wide))
    }
}

#[cfg(not(windows))]
mod platform {
    use std::path::Path;

    use super::ExtractedIcon;

    pub fn extract(_path: &Path) -> Option<ExtractedIcon> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_downsamples_and_upsamples_to_64x64_without_dark_fringing() {
        // 256x256 -> 64x64 uniform color preservation.
        let src = vec![7u8; 256 * 256 * 4];
        let out = resize_to_icon_size(&src, 256, 256);
        assert_eq!(out.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        assert!(out.iter().all(|b| *b == 7));

        // 48x48 -> 64x64 bilinear upsample of crisp white-on-transparent edge has zero dark fringe.
        let mut edge = vec![0u8; 48 * 48 * 4];
        for y in 0..48 {
            for x in 0..24 {
                let i = (y * 48 + x) * 4;
                edge[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let up = resize_to_icon_size(&edge, 48, 48);
        assert_eq!(up.len(), 64 * 64 * 4);
        for px in up.as_chunks::<4>().0 {
            if px[3] > 0 {
                assert_eq!(
                    (px[0], px[1], px[2]),
                    (255, 255, 255),
                    "semi-transparent edge pixel must not darken toward black: {px:?}"
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn extracts_crisp_64x64_system_exe_icon_without_touching_caller_com() {
        let exe = [
            "C:\\Windows\\System32\\notepad.exe",
            "C:\\Windows\\explorer.exe",
        ]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .expect("system exe present");
        let icon = extract_exe_icon_bgra(exe).expect("64x64 exe icon extracted");
        assert_eq!((icon.width, icon.height), (64, 64));
        assert_eq!(icon.bgra.len(), 16_384);
        let visible = icon
            .bgra
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 0)
            .count();
        assert!(
            visible > 128,
            "expected non-empty icon, got {visible} visible px"
        );
    }
}
