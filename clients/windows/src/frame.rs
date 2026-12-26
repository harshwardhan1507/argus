//! Captured pixels to the frame that is sent, pure: D3D11 readback rows to a
//! packed BGRA image, the full-screen crop, the Private-mode composite (only
//! the target's own window captures on black, nothing else), downscaling,
//! and the 24-bit BGR rows the JPEG encoder takes.

/// Packed 8-bit BGRA, `width * 4` bytes per row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bgra {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// Snapshot of capture frame-freshness telemetry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameStats {
    pub dropped_stale_frames: u64,
    pub last_frame_age_ms: Option<u64>,
}

/// Age of a frame in milliseconds between arrival and consumption (saturating).
pub fn frame_age_ms(arrived_at: std::time::Instant, now: std::time::Instant) -> u64 {
    u64::try_from(now.saturating_duration_since(arrived_at).as_millis()).unwrap_or(u64::MAX)
}

/// Holds at most one unread frame: the newest one. Replacing an unread frame
/// returns it for disposal and increments `dropped_stale_frames`.
#[derive(Debug)]
pub struct FrameSlot<T> {
    latest: Option<(T, std::time::Instant)>,
    dropped_stale_frames: u64,
    last_frame_age_ms: Option<u64>,
}

impl<T> Default for FrameSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> FrameSlot<T> {
    pub fn new() -> Self {
        Self {
            latest: None,
            dropped_stale_frames: 0,
            last_frame_age_ms: None,
        }
    }

    /// Store `frame` as the newest frame. If an older frame was still waiting,
    /// count it as dropped and return it so the caller can release it outside
    /// any lock.
    pub fn replace(&mut self, frame: T, arrived_at: std::time::Instant) -> Option<T> {
        let old = self.latest.replace((frame, arrived_at)).map(|(f, _)| f);
        if old.is_some() {
            self.dropped_stale_frames = self.dropped_stale_frames.saturating_add(1);
        }
        old
    }

    /// Take the newest waiting frame and record its age in milliseconds.
    pub fn take(&mut self, now: std::time::Instant) -> Option<(T, u64)> {
        let (frame, arrived_at) = self.latest.take()?;
        let age_ms = frame_age_ms(arrived_at, now);
        self.last_frame_age_ms = Some(age_ms);
        Some((frame, age_ms))
    }

    /// Drop any waiting frame on teardown without overwriting `last_frame_age_ms`.
    pub fn take_discard(&mut self) -> Option<T> {
        self.latest.take().map(|(f, _)| f)
    }

    pub fn stats(&self) -> FrameStats {
        FrameStats {
            dropped_stale_frames: self.dropped_stale_frames,
            last_frame_age_ms: self.last_frame_age_ms,
        }
    }
}

/// Standard Windows baseline DPI (100% scaling).
pub const BASE_DPI: u32 = 96;

/// Convert a Windows DPI value (e.g. 96, 120, 144) to its scale factor.
/// Invalid/zero DPI defaults to `1.0`.
pub fn dpi_scale(dpi: u32) -> f64 {
    if dpi == 0 { 1.0 } else { dpi as f64 / BASE_DPI as f64 }
}

fn sanitize_scale(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 { scale } else { 1.0 }
}

/// Convert a logical coordinate or length to physical pixels at `scale`.
/// Non-positive or non-finite scales default to `1.0`.
pub fn logical_to_physical(px: f64, scale: f64) -> f64 {
    px * sanitize_scale(scale)
}

/// Convert a physical pixel coordinate or length back to logical units at `scale`.
/// Non-positive or non-finite scales default to `1.0`.
pub fn physical_to_logical(px: f64, scale: f64) -> f64 {
    px / sanitize_scale(scale)
}

/// Limit the longer edge before encoding. A second resize by the model
/// can put its pixel coordinates in a different space than the sent frame
/// (and the brain refuses frames over 16 MP).
pub const MAX_EDGE: u32 = 1920;

/// Scale down until neither edge is over `max_edge` (box filter, aspect kept).
pub fn fit(src: Bgra, max_edge: u32) -> Bgra {
    let edge = max_edge.max(1);
    if src.height <= src.width.max(edge) || src.width == 0 {
        return downscale(src, edge);
    }
    // Fix the height directly. A narrow crop may already be one pixel wide.
    let width = ((src.width as u64 * edge as u64) / src.height as u64).max(1) as u32;
    resize(src, width, edge)
}

/// Whether a captured frame's content size has pixels to read. Windows
/// Graphics Capture sends 0x0 (or negative) sizes while a window is
/// minimized or being resized; such a frame is skipped.
pub fn has_pixels(width: i32, height: i32) -> bool {
    width > 0 && height > 0
}

impl Bgra {
    pub fn black(width: u32, height: u32) -> Bgra {
        let mut data = vec![0u8; width as usize * height as usize * 4];
        for px in data.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Bgra { width, height, data }
    }

    /// Rows of a mapped staging texture (`row_pitch` bytes apart, padded).
    pub fn from_rows(width: u32, height: u32, row_pitch: usize, src: &[u8]) -> Result<Bgra, String> {
        let row = width as usize * 4;
        if row_pitch < row || src.len() < row_pitch * (height as usize).saturating_sub(1) + row {
            return Err("capture: short texture readback".into());
        }
        let mut data = Vec::with_capacity(row * height as usize);
        for y in 0..height as usize {
            data.extend_from_slice(&src[y * row_pitch..y * row_pitch + row]);
        }
        Ok(Bgra { width, height, data })
    }

    fn px(&self, x: u32, y: u32) -> &[u8] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        &self.data[i..i + 4]
    }
}

/// A capture's buffers keep the size they were made with. A frame whose
/// content (`[width, height]`) is larger than they are holds only the part
/// that fits: the window grew since.
pub fn cut_off(content: [i32; 2], buffers: [i32; 2]) -> bool {
    content[0] > buffers[0] || content[1] > buffers[1]
}

fn clamp_rect(r: [f64; 4], w: u32, h: u32) -> Option<[u32; 4]> {
    let x0 = r[0].floor().max(0.0) as i64;
    let y0 = r[1].floor().max(0.0) as i64;
    let x1 = ((r[0] + r[2]).ceil() as i64).min(w as i64);
    let y1 = ((r[1] + r[3]).ceil() as i64).min(h as i64);
    (x1 > x0 && y1 > y0).then_some([x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32])
}

/// The part of `src` (whose top-left pixel is at global `origin`) inside
/// `region` (global pixels).
pub fn crop(src: &Bgra, origin: [f64; 2], region: [f64; 4]) -> Result<Bgra, String> {
    let local = [region[0] - origin[0], region[1] - origin[1], region[2], region[3]];
    let [x, y, w, h] = clamp_rect(local, src.width, src.height).ok_or("capture: region outside the display")?;
    let mut data = Vec::with_capacity(w as usize * h as usize * 4);
    for row in y..y + h {
        let start = (row as usize * src.width as usize + x as usize) * 4;
        data.extend_from_slice(&src.data[start..start + w as usize * 4]);
    }
    Ok(Bgra {
        width: w,
        height: h,
        data,
    })
}

/// One captured window of the target: its pixels and where they sit
/// (global pixels, top-left), and the parts of it the plan keeps.
pub struct Layer<'a> {
    pub image: &'a Bgra,
    pub origin: [f64; 2],
    pub keep: [f64; 4],
}

/// Private mode: a black frame of `region`, with each layer's own pixels
/// painted inside its `keep` rect, bottom layer first. Pixels from anything
/// but these per-window captures never enter it.
pub fn composite(region: [f64; 4], layers: &[Layer]) -> Bgra {
    let w = region[2].round().max(1.0) as u32;
    let h = region[3].round().max(1.0) as u32;
    let mut out = Bgra::black(w, h);
    for l in layers {
        let local = [l.keep[0] - region[0], l.keep[1] - region[1], l.keep[2], l.keep[3]];
        let Some([x, y, kw, kh]) = clamp_rect(local, w, h) else {
            continue;
        };
        // Find contiguous source columns, then reuse each span across rows.
        let src_x = |ox: u32| region[0] + ox as f64 - l.origin[0];
        let mut ox = x;
        while ox < x + kw {
            let gx = src_x(ox);
            if !(0.0..l.image.width as f64).contains(&gx) {
                ox += 1;
                continue;
            }
            let sx = gx as u32;
            // Usually one run. With fractional origins the global-to-window
            // calculation can repeat or skip a column at a rounding boundary.
            let limit = (x + kw - ox).min(l.image.width - sx);
            let len = (1..limit).find(|&i| src_x(ox + i) as u32 != sx + i).unwrap_or(limit);
            let bytes = len as usize * 4;
            for oy in y..y + kh {
                let gy = region[1] + oy as f64 - l.origin[1];
                if !(0.0..l.image.height as f64).contains(&gy) {
                    continue;
                }
                let s = (gy as usize * l.image.width as usize + sx as usize) * 4;
                let d = (oy as usize * w as usize + ox as usize) * 4;
                let src = &l.image.data[s..s + bytes];
                let dst = &mut out.data[d..d + bytes];
                for (to, from) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                    to[..3].copy_from_slice(&from[..3]); // keep the frame opaque
                }
            }
            ox += len;
        }
    }
    out
}

/// Scale down to at most `max_width` wide (box filter), keeping the aspect.
pub fn downscale(src: Bgra, max_width: u32) -> Bgra {
    if src.width <= max_width {
        return src;
    }
    let w = max_width;
    let h = ((src.height as u64 * w as u64) / src.width as u64).max(1) as u32;
    resize(src, w, h)
}

fn resize(src: Bgra, w: u32, h: u32) -> Bgra {
    let mut data = vec![0u8; w as usize * h as usize * 4];
    for y in 0..h {
        let y0 = y as u64 * src.height as u64 / h as u64;
        let y1 = ((y as u64 + 1) * src.height as u64 / h as u64).max(y0 + 1);
        for x in 0..w {
            let x0 = x as u64 * src.width as u64 / w as u64;
            let x1 = ((x as u64 + 1) * src.width as u64 / w as u64).max(x0 + 1);
            let mut acc = [0u64; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let p = src.px(sx as u32, sy as u32);
                    for c in 0..4 {
                        acc[c] += p[c] as u64;
                    }
                }
            }
            let n = (y1 - y0) * (x1 - x0);
            let i = (y as usize * w as usize + x as usize) * 4;
            for c in 0..4 {
                data[i + c] = (acc[c] / n) as u8;
            }
        }
    }
    Bgra {
        width: w,
        height: h,
        data,
    }
}

/// 24-bit BGR rows (GUID_WICPixelFormat24bppBGR), each padded to 4 bytes.
/// Returns the stride and the buffer.
pub fn to_bgr24(src: &Bgra) -> (u32, Vec<u8>) {
    let stride = (src.width as usize * 3).div_ceil(4) * 4;
    let mut out = vec![0u8; stride * src.height as usize];
    for y in 0..src.height as usize {
        for x in 0..src.width as usize {
            let s = (y * src.width as usize + x) * 4;
            let d = y * stride + x * 3;
            out[d..d + 3].copy_from_slice(&src.data[s..s + 3]);
        }
    }
    (stride as u32, out)
}

/// Why Windows.Graphics.Capture cannot start, or None when it can (public
/// #1266, from public #1013). `session`: this process's Windows session id;
/// `supported`: what `GraphicsCaptureSession::IsSupported` returned. The
/// check's own error is kept: it used to read as "not supported", which on
/// Windows 11 sent people looking at their Windows version. Session 0 (an
/// SSH or service logon) has no desktop to capture.
pub fn capture_unavailable(session: Option<u32>, supported: Result<bool, String>) -> Option<String> {
    if session == Some(0) {
        return Some(
            "capture: this process runs in Windows session 0 (an SSH or service logon), which has no desktop \
             to capture. Run freefall-windows from a signed-in desktop session, or use --fake"
                .into(),
        );
    }
    match supported {
        Ok(true) => None,
        Ok(false) => Some(
            "capture: Windows says screen capture (Windows.Graphics.Capture) is not available in this session. \
             It needs Windows 10 1903 or later and a desktop with a display driver: a remote, virtual or \
             locked-down session (no GPU or Basic Display Adapter only, capture blocked by policy) can turn it \
             off. Run freefall-windows from the signed-in desktop of this PC, or use --fake to check the rest"
                .into(),
        ),
        Err(e) => Some(format!(
            "capture: the Windows.Graphics.Capture check failed: {e}. Run freefall-windows from the signed-in \
             desktop of this PC, and include this line if you report it"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_in_session_zero_names_the_session_not_the_windows_version() {
        let why = capture_unavailable(Some(0), Err("the specified service is not installed".into())).unwrap();
        assert!(why.contains("session 0"), "{why}");
        assert!(!why.contains("1903"), "{why}");
    }

    #[test]
    fn capture_reports_the_real_error_and_what_to_try() {
        assert_eq!(capture_unavailable(Some(7), Ok(true)), None);
        assert_eq!(capture_unavailable(None, Ok(true)), None);
        let off = capture_unavailable(Some(7), Ok(false)).unwrap();
        assert!(
            off.contains("not available in this session") && off.contains("--fake"),
            "{off}"
        );
        let why = capture_unavailable(Some(7), Err("Class not registered (0x80040154)".into())).unwrap();
        assert!(
            why.contains("0x80040154") && why.contains("check failed") && !why.contains("1903"),
            "{why}"
        );
        // A session id that cannot be read does not count as session 0.
        assert!(capture_unavailable(None, Ok(false)).unwrap().contains("not available"));
    }

    #[test]
    fn empty_capture_frames_have_no_pixels() {
        assert!(!has_pixels(0, 720));
        assert!(!has_pixels(1280, 0));
        assert!(!has_pixels(-1, -1));
        assert!(!has_pixels(0, 0));
        assert!(has_pixels(1280, 720));
        assert!(has_pixels(1, 1));
    }

    #[test]
    fn fit_caps_the_height_of_portrait_frames() {
        // Capping only the width left the longer edge over the limit.
        for ((w, h), want) in [
            ((2160, 3840), (1080, 1920)), // was 1920x3413
            ((1600, 2560), (1200, 1920)), // was sent as it is
            ((1920, 2880), (1280, 1920)), // was sent as it is
            ((1, 2160), (1, 1920)),       // width cannot shrink any further
            ((2, 4096), (1, 1920)),
            ((1001, 3000), (640, 1920)), // round only the short edge
        ] {
            let out = fit(Bgra::black(w, h), MAX_EDGE);
            assert_eq!((out.width, out.height), want, "{w}x{h}");
        }
        // Landscape frames keep the size the width cap gave them.
        for ((w, h), want) in [
            ((3840, 2160), (1920, 1080)),
            ((3440, 1440), (1920, 803)),
            ((1920, 1080), (1920, 1080)),
            ((1080, 1920), (1080, 1920)),
        ] {
            let out = fit(Bgra::black(w, h), MAX_EDGE);
            assert_eq!((out.width, out.height), want, "{w}x{h}");
        }
    }

    #[test]
    fn fit_averages_rows_even_when_the_width_cannot_shrink() {
        let mut strip = Bgra::black(1, 4);
        for (i, px) in strip.data.chunks_exact_mut(4).enumerate() {
            px[0] = 20 * i as u8;
        }
        let out = fit(strip, 2);
        assert_eq!((out.width, out.height), (1, 2));
        assert_eq!(out.data, [10, 0, 0, 255, 50, 0, 0, 255]);
    }

    #[test]
    fn fit_keeps_both_edges_within_the_cap_and_the_aspect() {
        for w in 1..=40 {
            for h in 1..=40 {
                let src = Bgra::black(w, h);
                let out = fit(src.clone(), 16);
                let got = format!("{w}x{h} -> {}x{}", out.width, out.height);
                if w.max(h) <= 16 {
                    assert_eq!(out, src, "{got}");
                    continue;
                }
                if h <= w {
                    assert_eq!(out, downscale(src, 16), "{got}");
                }
                assert_eq!(out.width.max(out.height), 16, "{got}");
                assert!(out.width.min(out.height) >= 1, "{got}");
                let skew = (out.width * h).abs_diff(out.height * w);
                assert!(skew <= w.max(h), "{got}");
            }
        }
    }

    /// Frame pixel -> global point, the way the session maps a click on
    /// the frame it sent (`Mapping` in the core).
    fn click(region: [f64; 4], out: &Bgra, px: i64, py: i64) -> (f64, f64) {
        freefall_client_core::plan::Mapping {
            region,
            frame: [out.width, out.height],
        }
        .to_global(px, py)
        .unwrap()
    }

    #[test]
    fn clicks_on_a_fitted_portrait_frame_land_on_both_axes() {
        // A 2160x3840 portrait monitor to the right of a 1920-wide one. The
        // width-only cap sent this as 1920x3413, over the long-edge limit.
        let region = [1920.0, 0.0, 2160.0, 3840.0];
        let old = downscale(Bgra::black(2160, 3840), MAX_EDGE);
        assert_eq!((old.width, old.height), (1920, 3413));
        let out = fit(Bgra::black(2160, 3840), MAX_EDGE);
        assert_eq!((out.width, out.height), (1080, 1920));
        // Each frame pixel covers 2x2 screen pixels; its centre is +1.
        assert_eq!(click(region, &out, 0, 0), (1921.0, 1.0));
        assert_eq!(click(region, &out, 540, 960), (1920.0 + 1081.0, 1921.0));
        assert_eq!(click(region, &out, 1079, 1919), (1920.0 + 2159.0, 3839.0));
        // The bottom row of the frame reaches the bottom of the monitor,
        // and a point past the frame is refused rather than clamped.
        let map = freefall_client_core::plan::Mapping {
            region,
            frame: [out.width, out.height],
        };
        assert!(map.to_global(0, 1920).is_err());
        assert!(map.to_global(1080, 0).is_err());
        // A narrow crop that does not divide evenly keeps each axis on
        // its own scale: the last pixel still lands inside the region.
        let region = [0.0, 0.0, 1001.0, 3000.0];
        let out = fit(Bgra::black(1001, 3000), MAX_EDGE);
        assert_eq!((out.width, out.height), (640, 1920));
        let (x, y) = click(region, &out, 639, 1919);
        assert!(
            (1000.0..1001.0).contains(&x) && (2998.0..3000.0).contains(&y),
            "{x},{y}"
        );
    }

    #[test]
    fn clicks_on_a_landscape_frame_map_as_before() {
        // Landscape frames are fitted exactly as the width-only cap did.
        let region = [0.0, 0.0, 3840.0, 2160.0];
        let out = fit(Bgra::black(3840, 2160), MAX_EDGE);
        assert_eq!(out, downscale(Bgra::black(3840, 2160), MAX_EDGE));
        assert_eq!((out.width, out.height), (1920, 1080));
        assert_eq!(click(region, &out, 0, 0), (1.0, 1.0));
        assert_eq!(click(region, &out, 960, 540), (1921.0, 1081.0));
        assert_eq!(click(region, &out, 1919, 1079), (3839.0, 2159.0));
        // A 1920x1080 screen is sent as it is: one frame pixel per point.
        let region = [-1920.0, 0.0, 1920.0, 1080.0];
        let out = fit(Bgra::black(1920, 1080), MAX_EDGE);
        assert_eq!((out.width, out.height), (1920, 1080));
        assert_eq!(click(region, &out, 100, 200), (-1820.0 + 0.5, 200.5));
    }

    fn solid(w: u32, h: u32, bgr: [u8; 3]) -> Bgra {
        let mut b = Bgra::black(w, h);
        for px in b.data.chunks_exact_mut(4) {
            px[..3].copy_from_slice(&bgr);
        }
        b
    }

    #[test]
    fn readback_strips_row_padding() {
        let mut rows = vec![0u8; 2 * 16];
        rows[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        rows[16..24].copy_from_slice(&[9, 10, 11, 12, 13, 14, 15, 16]);
        let b = Bgra::from_rows(2, 2, 16, &rows).unwrap();
        assert_eq!(b.data, (1..=16).collect::<Vec<u8>>());
        assert!(Bgra::from_rows(2, 2, 4, &rows).is_err());
        assert!(Bgra::from_rows(2, 3, 16, &rows).is_err());
    }

    #[test]
    fn a_frame_is_cut_off_only_when_its_content_outgrew_the_buffers() {
        assert!(!cut_off([522, 379], [522, 379]));
        assert!(!cut_off([400, 300], [522, 379]), "a smaller window fits");
        assert!(cut_off([900, 379], [522, 379]), "wider");
        assert!(cut_off([522, 640], [522, 379]), "taller");
        assert!(cut_off([900, 300], [522, 379]), "wider and shorter is still cut off");
    }

    #[test]
    fn crop_takes_the_region_from_a_display_with_an_origin() {
        let mut d = solid(4, 2, [0, 0, 0]);
        let (x, y, width) = (3, 1, 4);
        d.data[(y * width + x) * 4] = 77; // pixel (3, 1)
        let c = crop(&d, [-4.0, 0.0], [-1.0, 1.0, 1.0, 1.0]).unwrap();
        assert_eq!((c.width, c.height, c.data[0]), (1, 1, 77));
        assert!(crop(&d, [0.0, 0.0], [10.0, 10.0, 5.0, 5.0]).is_err());
    }

    #[test]
    fn composite_holds_only_the_target_windows_on_black() {
        let red = solid(4, 4, [0, 0, 255]);
        let blue = solid(4, 4, [255, 0, 0]);
        // Region 10x6 at (100, 100). Red window at (101, 101), blue at (104, 102) on top of it.
        let layers = [
            Layer {
                image: &red,
                origin: [101.0, 101.0],
                keep: [101.0, 101.0, 4.0, 4.0],
            },
            Layer {
                image: &blue,
                origin: [104.0, 102.0],
                keep: [104.0, 102.0, 4.0, 4.0],
            },
        ];
        let out = composite([100.0, 100.0, 10.0, 6.0], &layers);
        let at = |x: usize, y: usize| out.data[(y * 10 + x) * 4..(y * 10 + x) * 4 + 3].to_vec();
        assert_eq!((out.width, out.height), (10, 6));
        assert_eq!(at(0, 0), vec![0, 0, 0], "padding is black");
        assert_eq!(at(1, 1), vec![0, 0, 255]);
        assert_eq!(at(4, 2), vec![255, 0, 0], "upper window wins");
        assert_eq!(at(9, 0), vec![0, 0, 0]);
        // A keep rect larger than the capture: the uncaptured part stays black.
        let small = solid(1, 1, [9, 9, 9]);
        let out = composite(
            [0.0, 0.0, 3.0, 1.0],
            &[Layer {
                image: &small,
                origin: [0.0, 0.0],
                keep: [0.0, 0.0, 3.0, 1.0],
            }],
        );
        assert_eq!(&out.data[..3], &[9, 9, 9]);
        assert_eq!(&out.data[4..7], &[0, 0, 0]);
    }

    #[test]
    fn composite_keeps_lower_pixels_outside_the_upper_capture() {
        let region = [-3.0, -1.0, 5.0, 3.0];
        let lower = solid(5, 3, [9, 7, 8]);
        let mut upper = solid(3, 2, [0, 7, 8]);
        for (i, pixel) in upper.data.chunks_exact_mut(4).enumerate() {
            pixel[0] = i as u8 + 1;
            pixel[3] = 0;
        }
        // The upper window's keep rect is larger than its captured pixels.
        let layers = [
            Layer {
                image: &lower,
                origin: [-3.0, -1.0],
                keep: region,
            },
            Layer {
                image: &upper,
                origin: [-2.0, -1.0],
                keep: region,
            },
        ];
        let out = composite(region, &layers);
        let expected = [9, 1, 2, 3, 9, 9, 4, 5, 6, 9, 9, 9, 9, 9, 9];
        let pixels: Vec<_> = expected.into_iter().flat_map(|blue| [blue, 7, 8, 255]).collect();
        assert_eq!(out.data, pixels);
    }

    #[test]
    fn composite_keeps_the_pixel_mapping_at_fractional_origins() {
        let mut image = solid(7, 1, [0, 0, 0]);
        for (i, pixel) in image.data.chunks_exact_mut(4).enumerate() {
            pixel[0] = i as u8 + 1;
        }
        let layer = Layer {
            image: &image,
            origin: [0.1, 0.0],
            keep: [1.1, 0.0, 5.0, 1.0],
        };
        // At x=4, (0.1 + 4) - 0.1 rounds just below 4, repeating column 3.
        let out = composite([0.1, 0.0, 7.0, 1.0], &[layer]);
        let blue: Vec<_> = out.data.chunks_exact(4).map(|p| p[0]).collect();
        assert_eq!(blue, [0, 2, 3, 4, 4, 6, 0]);
    }

    /// The per-pixel compositor `composite` replaced: one window lookup per
    /// pixel. The column runs must give the same bytes.
    fn composite_per_pixel(region: [f64; 4], layers: &[Layer]) -> Bgra {
        let w = region[2].round().max(1.0) as u32;
        let h = region[3].round().max(1.0) as u32;
        let mut out = Bgra::black(w, h);
        for l in layers {
            let local = [l.keep[0] - region[0], l.keep[1] - region[1], l.keep[2], l.keep[3]];
            let Some([x, y, kw, kh]) = clamp_rect(local, w, h) else {
                continue;
            };
            for oy in y..y + kh {
                for ox in x..x + kw {
                    let gx = region[0] + ox as f64 - l.origin[0];
                    let gy = region[1] + oy as f64 - l.origin[1];
                    if gx < 0.0 || gy < 0.0 || gx >= l.image.width as f64 || gy >= l.image.height as f64 {
                        continue;
                    }
                    let src = l.image.px(gx as u32, gy as u32);
                    let i = (oy as usize * w as usize + ox as usize) * 4;
                    out.data[i..i + 3].copy_from_slice(&src[..3]);
                }
            }
        }
        out
    }

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        /// A whole number in [-span, span] plus a fraction. Region and
        /// origins share these fractions, so global-to-window positions land
        /// just below or above whole columns as often as they do on screen.
        fn coord(&mut self, span: u64) -> f64 {
            const FRACTIONS: [f64; 8] = [0.0, 0.0, 0.1, 0.2, 0.25, 0.3, 0.7, 0.9];
            let whole = (self.next() % (2 * span + 1)) as f64 - span as f64;
            whole + FRACTIONS[(self.next() % 8) as usize]
        }
    }

    #[test]
    fn composite_matches_the_per_pixel_mapping_on_random_layouts() {
        let mut r = Rng(0x9e37_79b9_7f4a_7c15);
        for _ in 0..2_000 {
            let region = [
                r.coord(50),
                r.coord(50),
                r.coord(30).abs() + 1.0,
                r.coord(20).abs() + 1.0,
            ];
            let images: Vec<Bgra> = (0..1 + r.next() % 3)
                .map(|_| {
                    let (w, h) = (1 + r.next() % 40, 1 + r.next() % 30);
                    let data = (0..w * h * 4).map(|_| r.next() as u8).collect();
                    Bgra {
                        width: w as u32,
                        height: h as u32,
                        data,
                    }
                })
                .collect();
            let layers: Vec<Layer> = images
                .iter()
                .map(|image| Layer {
                    image,
                    origin: [r.coord(60), r.coord(60)],
                    keep: [r.coord(60), r.coord(60), r.coord(45).abs(), r.coord(45).abs()],
                })
                .collect();
            assert_eq!(
                composite(region, &layers).data,
                composite_per_pixel(region, &layers).data,
                "region {region:?}"
            );
        }
    }

    #[test]
    fn downscale_keeps_aspect_and_averages() {
        let mut b = solid(4, 2, [0, 0, 0]);
        b.data[0] = 200; // (0,0) blue 200
        let d = downscale(b.clone(), 2);
        assert_eq!((d.width, d.height), (2, 1));
        assert_eq!(d.data[0], 50, "four pixels averaged");
        assert_eq!(downscale(b.clone(), 1920), b, "small frames untouched");
    }

    #[test]
    fn bgr24_rows_are_padded_to_four_bytes() {
        let (stride, buf) = to_bgr24(&solid(3, 2, [1, 2, 3]));
        assert_eq!(stride, 12);
        assert_eq!(&buf[..9], &[1, 2, 3, 1, 2, 3, 1, 2, 3]);
        assert_eq!(buf.len(), 24);
    }

    #[test]
    fn frame_age_ms_handles_elapsed_and_reversed_instants() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(42);
        assert_eq!(frame_age_ms(t0, t0), 0);
        assert_eq!(frame_age_ms(t0, t1), 42);
        assert_eq!(frame_age_ms(t1, t0), 0, "saturates when now < arrived_at");
    }

    #[test]
    fn frame_slot_keeps_only_newest_and_tracks_stale_drops_and_age() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let mut slot = FrameSlot::new();
        assert_eq!(slot.stats(), FrameStats::default());

        assert_eq!(slot.replace("frame-1", t0), None);
        assert_eq!(slot.replace("frame-2", t0 + Duration::from_millis(10)), Some("frame-1"));
        assert_eq!(slot.replace("frame-3", t0 + Duration::from_millis(25)), Some("frame-2"));
        assert_eq!(
            slot.stats(),
            FrameStats {
                dropped_stale_frames: 2,
                last_frame_age_ms: None,
            }
        );

        let (frame, age_ms) = slot.take(t0 + Duration::from_millis(40)).unwrap();
        assert_eq!(frame, "frame-3");
        assert_eq!(age_ms, 15);
        assert_eq!(
            slot.stats(),
            FrameStats {
                dropped_stale_frames: 2,
                last_frame_age_ms: Some(15),
            }
        );
        assert!(slot.take(t0 + Duration::from_millis(50)).is_none());

        // Discard on close keeps last_frame_age_ms intact.
        assert_eq!(slot.replace("frame-4", t0 + Duration::from_millis(50)), None);
        assert_eq!(slot.take_discard(), Some("frame-4"));
        assert_eq!(
            slot.stats(),
            FrameStats {
                dropped_stale_frames: 2,
                last_frame_age_ms: Some(15),
            }
        );
    }

    #[test]
    fn vault_blackout_masks_fullscreen_crop_and_preserves_unmasked_pixels() {
        use freefall_client_core::privacy::{CapturePlan, black_out};

        let region = [100.0, 200.0, 6.0, 4.0];
        let src = solid(6, 4, [11, 22, 33]);
        let mut img = crop(&src, [100.0, 200.0], region).unwrap();
        let plan = CapturePlan {
            region,
            keep: None,
            windows: None,
            hide: vec![[101.0, 201.0, 2.0, 2.0]],
            hide_password_managers: true,
        };
        let hide = plan.hidden_after_grab(|| vec![[104.0, 200.0, 2.0, 2.0]]);
        black_out(&mut img.data, img.width, img.height, 4, plan.region, &hide);

        let rgb = |x: u32, y: u32| img.px(x, y)[..3].to_vec();
        // Pre-grab vault rect (local x=1..3, y=1..3).
        for y in 1..3 {
            for x in 1..3 {
                assert_eq!(rgb(x, y), vec![0, 0, 0], "pre-grab vault pixel ({x},{y})");
            }
        }
        // Vault rect that opened during the grab (local x=4..6, y=0..2).
        for y in 0..2 {
            for x in 4..6 {
                assert_eq!(rgb(x, y), vec![0, 0, 0], "post-grab vault pixel ({x},{y})");
            }
        }
        // Unmasked pixels remain intact.
        assert_eq!(rgb(0, 0), vec![11, 22, 33]);
        assert_eq!(rgb(5, 3), vec![11, 22, 33]);
    }

    #[test]
    fn vault_blackout_masks_private_composite_frames() {
        use freefall_client_core::privacy::{CapturePlan, black_out};

        let region = [0.0, 0.0, 8.0, 6.0];
        let target_win = solid(6, 4, [200, 100, 50]);
        let layers = [Layer {
            image: &target_win,
            origin: [1.0, 1.0],
            keep: [1.0, 1.0, 6.0, 4.0],
        }];
        let mut img = composite(region, &layers);
        let plan = CapturePlan {
            region,
            keep: Some(vec![[1.0, 1.0, 6.0, 4.0]]),
            windows: Some(1),
            hide: vec![[2.0, 2.0, 2.0, 2.0]],
            hide_password_managers: true,
        };
        let hide = plan.hidden_after_grab(|| vec![[5.0, 1.0, 2.0, 3.0]]);
        black_out(&mut img.data, img.width, img.height, 4, plan.region, &hide);

        let rgb = |x: u32, y: u32| img.px(x, y)[..3].to_vec();
        // Outside target window stays black.
        assert_eq!(rgb(0, 0), vec![0, 0, 0]);
        // Masked vault areas overlapping the target window are zeroed.
        for y in 2..4 {
            for x in 2..4 {
                assert_eq!(rgb(x, y), vec![0, 0, 0], "pre-grab vault ({x},{y})");
            }
        }
        for y in 1..4 {
            for x in 5..7 {
                assert_eq!(rgb(x, y), vec![0, 0, 0], "post-grab vault ({x},{y})");
            }
        }
        // Unmasked target window pixels stay visible.
        assert_eq!(rgb(1, 1), vec![200, 100, 50]);
        assert_eq!(rgb(4, 4), vec![200, 100, 50]);
    }

    /// Map a physical target point into sent-frame pixel coordinates and back
    /// through `Mapping::to_global`, returning the round-tripped global point.
    fn round_trip_click(region: [f64; 4], out: &Bgra, target: (f64, f64)) -> (f64, f64) {
        let fx = (((target.0 - region[0]) * out.width as f64) / region[2])
            .floor()
            .clamp(0.0, (out.width - 1) as f64) as i64;
        let fy = (((target.1 - region[1]) * out.height as f64) / region[3])
            .floor()
            .clamp(0.0, (out.height - 1) as f64) as i64;
        click(region, out, fx, fy)
    }

    #[test]
    fn dpi_scale_and_conversion_helpers_handle_standard_and_invalid_values() {
        assert_eq!(dpi_scale(0), 1.0);
        assert_eq!(dpi_scale(96), 1.0);
        assert_eq!(dpi_scale(120), 1.25);
        assert_eq!(dpi_scale(144), 1.5);
        assert_eq!(dpi_scale(192), 2.0);

        assert_eq!(logical_to_physical(1920.0, dpi_scale(96)), 1920.0);
        assert_eq!(logical_to_physical(1080.0, dpi_scale(96)), 1080.0);
        assert_eq!(logical_to_physical(1920.0, dpi_scale(120)), 2400.0);
        assert_eq!(logical_to_physical(1080.0, dpi_scale(120)), 1350.0);
        assert_eq!(logical_to_physical(1920.0, dpi_scale(144)), 2880.0);
        assert_eq!(logical_to_physical(1080.0, dpi_scale(144)), 1620.0);

        assert_eq!(physical_to_logical(2400.0, 1.25), 1920.0);
        assert_eq!(physical_to_logical(1620.0, 1.5), 1080.0);

        for bad in [0.0, -1.0, -1.5, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(logical_to_physical(500.0, bad), 500.0, "scale {bad}");
            assert_eq!(physical_to_logical(500.0, bad), 500.0, "scale {bad}");
        }
    }

    #[test]
    fn multi_dpi_crop_fit_and_mapping_round_trip() {
        for (dpi, expected_w, expected_h) in [(96u32, 1920u32, 1080u32), (120, 2400, 1350), (144, 2880, 1620)] {
            let scale = dpi_scale(dpi);
            let w = logical_to_physical(1920.0, scale).round() as u32;
            let h = logical_to_physical(1080.0, scale).round() as u32;
            assert_eq!((w, h), (expected_w, expected_h), "dpi {dpi}");

            let mut monitor = solid(w, h, [10, 20, 30]);
            // Stamp an interior marker at 25%, 75% of the physical monitor.
            let mx = (w / 4) as usize;
            let my = (h * 3 / 4) as usize;
            let mi = (my * w as usize + mx) * 4;
            monitor.data[mi..mi + 3].copy_from_slice(&[255, 0, 128]);

            let region = [0.0, 0.0, w as f64, h as f64];
            let cropped = crop(&monitor, [0.0, 0.0], region).unwrap();
            assert_eq!((cropped.width, cropped.height), (w, h), "dpi {dpi}");
            assert_eq!(&cropped.px(mx as u32, my as u32)[..3], &[255, 0, 128], "dpi {dpi}");

            let out = fit(cropped, MAX_EDGE);
            assert_eq!((out.width, out.height), (1920, 1080), "dpi {dpi}");

            for target in [
                (0.5, 0.5),
                (mx as f64 + 0.5, my as f64 + 0.5),
                (w as f64 / 2.0, h as f64 / 2.0),
                (w as f64 - 1.5, h as f64 - 1.5),
            ] {
                let (gx, gy) = round_trip_click(region, &out, target);
                assert!(
                    (gx - target.0).abs() <= 1.5 && (gy - target.1).abs() <= 1.5,
                    "dpi {dpi} target {target:?} -> ({gx}, {gy})"
                );
            }
        }
    }

    #[test]
    fn mixed_dpi_dual_monitor_crop_and_mapping() {
        // Layout A: left monitor 100% at x=0, right monitor 150% at x=1920.
        let left_origin = [0.0, 0.0];
        let right_origin = [1920.0, 0.0];
        let right_region = [1920.0, 0.0, 2880.0, 1620.0];

        let mut left = solid(1920, 1080, [1, 2, 3]);
        let l_idx = (200 * 1920 + 300) * 4;
        left.data[l_idx..l_idx + 3].copy_from_slice(&[11, 22, 33]);

        let mut right = solid(2880, 1620, [4, 5, 6]);
        let r_idx = (600 * 2880 + 900) * 4; // global (2820, 600)
        right.data[r_idx..r_idx + 3].copy_from_slice(&[44, 55, 66]);

        let sub_left = [100.0, 100.0, 800.0, 600.0];
        let c_left = crop(&left, left_origin, sub_left).unwrap();
        assert_eq!((c_left.width, c_left.height), (800, 600));
        assert_eq!(&c_left.px(200, 100)[..3], &[11, 22, 33]);
        let (gx, gy) = round_trip_click(sub_left, &c_left, (300.5, 200.5));
        assert_eq!((gx, gy), (300.5, 200.5));

        let sub_right = [2400.0, 300.0, 1200.0, 900.0];
        let c_right = crop(&right, right_origin, sub_right).unwrap();
        assert_eq!((c_right.width, c_right.height), (1200, 900));
        assert_eq!(&c_right.px(420, 300)[..3], &[44, 55, 66]);
        let f_right = fit(c_right, MAX_EDGE);
        assert_eq!((f_right.width, f_right.height), (1200, 900));
        let (gx, gy) = round_trip_click(sub_right, &f_right, (2820.5, 600.5));
        assert!((gx - 2820.5).abs() <= 1.0 && (gy - 600.5).abs() <= 1.0);

        let full_right = fit(crop(&right, right_origin, right_region).unwrap(), MAX_EDGE);
        assert_eq!((full_right.width, full_right.height), (1920, 1080));
        for target in [(1921.0, 1.0), (2820.5, 600.5), (4798.5, 1618.5)] {
            let (gx, gy) = round_trip_click(right_region, &full_right, target);
            assert!(
                (gx - target.0).abs() <= 1.5 && (gy - target.1).abs() <= 1.5,
                "right target {target:?} -> ({gx}, {gy})"
            );
        }

        // Layout B: negative secondary origin (-1920, 0) at 100%, primary at (0, 0) at 150%.
        let neg_origin = [-1920.0, 0.0];
        let neg_region = [-1920.0, 0.0, 1920.0, 1080.0];
        let mut neg = solid(1920, 1080, [7, 8, 9]);
        let n_idx = (540 * 1920 + 960) * 4; // global (-960, 540)
        neg.data[n_idx..n_idx + 3].copy_from_slice(&[77, 88, 99]);

        let c_neg = crop(&neg, neg_origin, neg_region).unwrap();
        assert_eq!(&c_neg.px(960, 540)[..3], &[77, 88, 99]);
        let (gx, gy) = round_trip_click(neg_region, &c_neg, (-960.5, 540.5));
        assert_eq!((gx, gy), (-960.5, 540.5));

        // Crop near the seam on both sides.
        let seam_neg = crop(&neg, neg_origin, [-10.0, 0.0, 10.0, 10.0]).unwrap();
        assert_eq!((seam_neg.width, seam_neg.height), (10, 10));
        assert_eq!(
            round_trip_click([-10.0, 0.0, 10.0, 10.0], &seam_neg, (-1.5, 5.5)),
            (-1.5, 5.5)
        );
    }

    #[test]
    fn mixed_dpi_composite_and_mapping_round_trip() {
        // Spanning region covering 100% left [-1920, 0) and 150% right [0, 2880).
        let region = [-1920.0, 0.0, 4800.0, 1620.0];
        let win_left = solid(400, 300, [10, 200, 30]);
        let win_right = solid(600, 450, [200, 30, 10]);

        let layers = [
            Layer {
                image: &win_left,
                origin: [-1500.0, 200.0],
                keep: [-1500.0, 200.0, 400.0, 300.0],
            },
            Layer {
                image: &win_right,
                origin: [1200.0, 500.0],
                keep: [1200.0, 500.0, 600.0, 450.0],
            },
        ];

        let comp = composite(region, &layers);
        assert_eq!((comp.width, comp.height), (4800, 1620));
        // Outside windows is black; inside each window keeps its exact BGR.
        assert_eq!(&comp.px(0, 0)[..3], &[0, 0, 0]);
        assert_eq!(&comp.px(420, 200)[..3], &[10, 200, 30]); // local x = -1500 - (-1920) = 420
        assert_eq!(&comp.px(3120, 500)[..3], &[200, 30, 10]); // local x = 1200 - (-1920) = 3120

        let out = fit(comp, MAX_EDGE);
        assert_eq!((out.width, out.height), (1920, 648));
        // Each frame pixel covers 2.5 x 2.5 physical px, so center error <= 1.25 px.
        for target in [(-1300.0, 350.0), (1500.0, 725.0), (2879.0, 1619.0), (-1919.0, 1.0)] {
            let (gx, gy) = round_trip_click(region, &out, target);
            assert!(
                (gx - target.0).abs() <= 2.0 && (gy - target.1).abs() <= 2.0,
                "composite target {target:?} -> ({gx}, {gy})"
            );
        }
    }
}
