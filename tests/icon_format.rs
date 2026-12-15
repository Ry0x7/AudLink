//! Guards `assets/audiorist.ico` layout: Explorer, `LoadImageW` and Inno Setup need
//! uncompressed 32-bit DIB frames up to 128px; only the 256px frame may be PNG.

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

#[test]
fn app_icon_has_dib_frames_and_png_256() {
    let ico = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/audiorist.ico")).unwrap();
    assert_eq!(
        (u16_at(&ico, 0), u16_at(&ico, 2)),
        (0, 1),
        "ICONDIR reserved/type"
    );
    let sizes: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];
    assert_eq!(u16_at(&ico, 4) as usize, sizes.len(), "frame count");

    for (k, &s) in sizes.iter().enumerate() {
        let e = 6 + 16 * k;
        let (w, h) = (u32::from(ico[e]), u32::from(ico[e + 1]));
        let (len, off) = (u32_at(&ico, e + 8) as usize, u32_at(&ico, e + 12) as usize);
        let blob = &ico[off..off + len];
        if s == 256 {
            assert_eq!((w, h), (0, 0), "256px entry encodes size as 0");
            assert_eq!(&blob[..4], b"\x89PNG", "256px frame must be PNG");
            continue;
        }
        assert_eq!((w, h), (s, s), "{s}px entry size");
        assert_eq!(u32_at(blob, 0), 40, "{s}px BITMAPINFOHEADER size");
        assert_eq!(u32_at(blob, 4), s, "{s}px biWidth");
        assert_eq!(u32_at(blob, 8), 2 * s, "{s}px biHeight = 2*h (XOR + AND)");
        assert_eq!(
            (u16_at(blob, 12), u16_at(blob, 14)),
            (1, 32),
            "{s}px planes/bpp"
        );
        assert_eq!(u32_at(blob, 16), 0, "{s}px biCompression = BI_RGB");
        let mask_stride = s.div_ceil(32) * 4;
        assert_eq!(
            len as u32,
            40 + s * s * 4 + mask_stride * s,
            "{s}px DIB length"
        );
    }
}
