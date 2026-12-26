//! Win32 overlay/dock host for the floating A.R.G.U.S. right-edge dock.
//!
//! Uses only the already-pinned `windows = "=0.101.0"` crate (no extra
//! dependencies). Renders a per-pixel alpha obsidian-glass dock anchored to the
//! right edge of the primary work area with zero-lag spring morphing:
//! - Idle dot: `28 × 28 px` (r=14), `8 px` from right bezel
//! - Hover pill: `48 × 240 px` (r=24), expanding strictly around `anchor_center_y`
//! - Extended strip: smoothly widens leftward out of the pill (`260 × 56` or pill+strip)
//!   so status/voice feedback feels attached to the dock instead of spawning a
//!   top-left rectangular window.

use std::cell::RefCell;
use std::ptr;

use serde_json::json;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GWL_EXSTYLE, GetCursorPos, GetWindowLongW, HWND_TOPMOST, KillTimer, PostMessageW,
    RegisterClassW, SPI_GETWORKAREA, SW_SHOWNOACTIVATE, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetTimer,
    SetWindowDisplayAffinity, SetWindowLongW, SetWindowPos, ShowWindow, SystemParametersInfoW, ULW_ALPHA,
    UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::dock::{DockConfig, DockMachine, DockState, RIGHT_MARGIN_PX, Rect, TASKBAR_CLEARANCE_PX, WorkArea};
use crate::frame;

/// Extended style for the floating dock host window:
/// always on top, hidden from Alt-Tab/taskbar, and non-activating by default
/// so hovering or showing the dock never steals keyboard focus.
pub const DOCK_EX_STYLE: WINDOW_EX_STYLE = WINDOW_EX_STYLE(WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0);

/// Base style for the borderless floating dock host window.
pub const DOCK_STYLE: WINDOW_STYLE = WS_POPUP;

/// Exclude (or include) the dock window from screen captures and screen shares.
pub fn apply_capture_exclusion(hwnd: HWND, exclude: bool) -> Result<(), String> {
    let affinity = if exclude { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    // SAFETY: `hwnd` is a caller-supplied top-level window handle and
    // `affinity` is a valid `WINDOW_DISPLAY_AFFINITY` constant.
    unsafe { SetWindowDisplayAffinity(hwnd, affinity).map_err(|e| format!("SetWindowDisplayAffinity: {e}")) }
}

/// Move and resize the dock window to the exact tight `rect` so transparent
/// regions never block right-edge scrollbars, keeping it topmost without
/// stealing focus.
pub fn resize_to_dock_rect(hwnd: HWND, rect: Rect, visible: bool) -> Result<(), String> {
    let visibility = if visible { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
    let flags = SWP_NOACTIVATE | visibility;
    // SAFETY: `hwnd` is a caller-supplied top-level window handle and all
    // coordinates/flags are plain values.
    unsafe {
        SetWindowPos(hwnd, Some(HWND_TOPMOST), rect.x, rect.y, rect.width, rect.height, flags)
            .map_err(|e| format!("SetWindowPos: {e}"))
    }
}

/// Toggle `WS_EX_NOACTIVATE` cleanly when the user focuses or blurs a text
/// input inside a flyout or the Settings window.
pub fn enable_input_activation(hwnd: HWND, allow: bool) {
    // SAFETY: reading and updating the extended style bits on a valid
    // caller-supplied `HWND`.
    unsafe {
        let current = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let no_activate = WS_EX_NOACTIVATE.0 as i32;
        let updated = if allow {
            current & !no_activate
        } else {
            current | no_activate
        };
        if updated != current {
            let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, updated);
        }
    }
}

/// State accent color rendered inside the dock orb and hairline glow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockAccent {
    Idle,
    Listening,
    Working,
    Danger,
    Done,
}

impl DockAccent {
    fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Idle => (255, 255, 255),
            Self::Listening => (56, 189, 248), // #38BDF8
            Self::Working => (167, 139, 250),  // #A78BFA
            Self::Danger => (239, 68, 68),     // #EF4444
            Self::Done => (34, 197, 94),       // #22C55E
        }
    }
}

/// Icon count in the `48×240` vertical pill (top to bottom):
/// 0=Voice/Ask, 1=Calendar, 2=Gmail, 3=GitHub, 4=PDF Notes, 5=Activity, 6=Settings
pub const PILL_ICON_COUNT: usize = 7;

const TIMER_DOCK_TICK: usize = 9001;
const WM_MOUSELEAVE: u32 = 0x02A3;

struct LiveDock {
    hwnd: HWND,
    parent: HWND,
    msg_action: u32,
    machine: DockMachine,
    accent: DockAccent,
    panel_opacity: f32,
    hovered_icon: Option<usize>,
    /// Fixed vertical center pixel in screen coordinates (never jumps on hover!).
    anchor_center_y: i32,
    /// Spring progress: 0.0 = IdleDot (28×28), 1.0 = HoverPill (48×240).
    morph: f32,
    morph_vel: f32,
    morph_target: f32,
    /// Secondary spring: 0.0 = collapsed, 1.0 = extended leftward status wing.
    wing: f32,
    wing_vel: f32,
    wing_target: f32,
    /// Animated pulse phase (radians) while Listening/Working.
    pulse: f32,
    /// Real smoothed microphone RMS level (0.0..=1.0) from WASAPI.
    mic_level: f32,
    /// Reusable pixel buffer to avoid per-frame heap allocation.
    pixels: Vec<u8>,
    dragging: bool,
    drag_moved: bool,
    drag_start_y: i32,
    drag_start_anchor_y: i32,
    start_ms: std::time::Instant,
    last_tick: std::time::Instant,
    tracking_leave: bool,
}

thread_local! {
    static LIVE_DOCK: RefCell<Option<LiveDock>> = const { RefCell::new(None) };
}

fn primary_work_area() -> WorkArea {
    let mut rc = RECT::default();
    // SAFETY: plain output struct for primary display work area.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rc as *mut _ as *mut _),
            Default::default(),
        )
    };
    if ok.is_ok() && rc.right > rc.left && rc.bottom > rc.top {
        WorkArea {
            left: rc.left,
            top: rc.top,
            right: rc.right,
            bottom: rc.bottom,
        }
    } else {
        WorkArea {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        }
    }
}

fn window_dpi_scale(hwnd: HWND) -> f64 {
    // SAFETY: `hwnd` is the live dock window handle.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    frame::dpi_scale(dpi)
}

fn now_ms(start: std::time::Instant) -> u64 {
    start.elapsed().as_millis() as u64
}

fn sync_dock_timer(d: &LiveDock) {
    let morph_busy = (d.morph - d.morph_target).abs() > 0.004 || d.morph_vel.abs() > 0.01;
    let wing_busy = (d.wing - d.wing_target).abs() > 0.004 || d.wing_vel.abs() > 0.01;
    let pulse_busy = matches!(d.accent, DockAccent::Listening | DockAccent::Working);
    // SAFETY: `d.hwnd` is owned by this thread.
    unsafe {
        if d.machine.needs_tick() || morph_busy || wing_busy {
            // 60 fps only while spring-morphing.
            let _ = SetTimer(Some(d.hwnd), TIMER_DOCK_TICK, 16, None);
        } else if pulse_busy {
            // Throttle steady listening/working waveform redraws to ~25 fps to cut CPU load.
            let _ = SetTimer(Some(d.hwnd), TIMER_DOCK_TICK, 40, None);
        } else {
            let _ = KillTimer(Some(d.hwnd), TIMER_DOCK_TICK);
        }
    }
}

fn step_spring(val: &mut f32, vel: &mut f32, target: f32, dt: f32) -> bool {
    let prev = *val;
    // Isle-style snappy, gently bouncy spring (underdamped ζ ≈ 0.56).
    let stiffness = 320.0_f32;
    let damping = 20.0_f32;
    let force = (target - *val) * stiffness - *vel * damping;
    *vel += force * dt;
    *val += *vel * dt;
    *val = val.clamp(-0.06, 1.09);
    if (*val - target).abs() <= 0.004 && vel.abs() <= 0.01 {
        *val = target;
        *vel = 0.0;
    }
    (*val - prev).abs() > 0.0005
}

fn icon_index_at(local_y: i32, height: i32) -> Option<usize> {
    if height <= 48 || local_y < 0 || local_y >= height {
        return None;
    }
    let pad = (height as f32 * 0.04) as i32;
    let usable = (height - pad * 2).max(1);
    let idx = ((local_y - pad) * PILL_ICON_COUNT as i32) / usable;
    Some(idx.clamp(0, (PILL_ICON_COUNT - 1) as i32) as usize)
}

#[inline]
fn blend_px(buf: &mut [u8], w: usize, h: usize, x: i32, y: i32, r: u8, g: u8, b: u8, a: f32) {
    if x < 0 || y < 0 || x as usize >= w || y as usize >= h || a <= 0.002 {
        return;
    }
    let sa = a.clamp(0.0, 1.0);
    let idx = (y as usize * w + x as usize) * 4;
    let inv = 1.0 - sa;
    let db = buf[idx] as f32 / 255.0;
    let dg = buf[idx + 1] as f32 / 255.0;
    let dr = buf[idx + 2] as f32 / 255.0;
    let da = buf[idx + 3] as f32 / 255.0;
    let out_a = sa + da * inv;
    if out_a <= 1e-4 {
        return;
    }
    buf[idx] = ((b as f32 / 255.0 * sa + db * inv).clamp(0.0, 1.0) * 255.0) as u8;
    buf[idx + 1] = ((g as f32 / 255.0 * sa + dg * inv).clamp(0.0, 1.0) * 255.0) as u8;
    buf[idx + 2] = ((r as f32 / 255.0 * sa + dr * inv).clamp(0.0, 1.0) * 255.0) as u8;
    buf[idx + 3] = (out_a.clamp(0.0, 1.0) * 255.0) as u8;
}

#[inline]
fn rounded_rect_sdf(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    if ox > 0.0 && oy > 0.0 {
        (ox * ox + oy * oy).sqrt() - r
    } else {
        qx.max(qy) - r
    }
}

fn draw_line(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    thick: f32,
    col: (u8, u8, u8),
    a: f32,
) {
    let steps = ((x1 - x0).abs().max((y1 - y0).abs()) * 1.6).ceil() as i32;
    let steps = steps.max(1);
    let rad = (thick * 0.5).max(0.6);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let cx = x0 + (x1 - x0) * t;
        let cy = y0 + (y1 - y0) * t;
        let ix0 = (cx - rad - 0.8).floor() as i32;
        let ix1 = (cx + rad + 0.8).ceil() as i32;
        let iy0 = (cy - rad - 0.8).floor() as i32;
        let iy1 = (cy + rad + 0.8).ceil() as i32;
        for py in iy0..=iy1 {
            for px in ix0..=ix1 {
                let dx = px as f32 + 0.5 - cx;
                let dy = py as f32 + 0.5 - cy;
                let d2 = dx * dx + dy * dy;
                let max_d = rad + 0.8;
                if d2 <= max_d * max_d {
                    let cov = (0.5 - (d2.sqrt() - rad)).clamp(0.0, 1.0);
                    blend_px(buf, w, h, px, py, col.0, col.1, col.2, a * cov);
                }
            }
        }
    }
}

fn draw_circle_stroke(
    buf: &mut [u8],
    w: usize,
    h: usize,
    cx: f32,
    cy: f32,
    r: f32,
    thick: f32,
    col: (u8, u8, u8),
    a: f32,
) {
    let outer = r + thick + 0.8;
    let ix0 = (cx - outer).floor() as i32;
    let ix1 = (cx + outer).ceil() as i32;
    let iy0 = (cy - outer).floor() as i32;
    let iy1 = (cy + outer).ceil() as i32;
    let half = (thick * 0.5).max(0.5);
    for py in iy0..=iy1 {
        for px in ix0..=ix1 {
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            let d = ((dx * dx + dy * dy).sqrt() - r).abs() - half;
            if d < 0.6 {
                let cov = (0.5 - d).clamp(0.0, 1.0);
                blend_px(buf, w, h, px, py, col.0, col.1, col.2, a * cov);
            }
        }
    }
}

fn draw_circle_fill(buf: &mut [u8], w: usize, h: usize, cx: f32, cy: f32, r: f32, col: (u8, u8, u8), a: f32) {
    let outer = r + 0.8;
    let ix0 = (cx - outer).floor() as i32;
    let ix1 = (cx + outer).ceil() as i32;
    let iy0 = (cy - outer).floor() as i32;
    let iy1 = (cy + outer).ceil() as i32;
    for py in iy0..=iy1 {
        for px in ix0..=ix1 {
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            let d2 = dx * dx + dy * dy;
            if d2 <= outer * outer {
                let cov = (0.5 - (d2.sqrt() - r)).clamp(0.0, 1.0);
                blend_px(buf, w, h, px, py, col.0, col.1, col.2, a * cov);
            }
        }
    }
}

fn draw_pill_icon(
    buf: &mut [u8],
    w: usize,
    h: usize,
    idx: usize,
    cx: f32,
    cy: f32,
    s: f32,
    accent: (u8, u8, u8),
    a: f32,
    hovered: bool,
) {
    let col = if idx == 0 {
        accent
    } else if hovered {
        (255, 255, 255)
    } else {
        (220, 224, 232)
    };
    let alpha = a * if hovered || idx == 0 { 0.98 } else { 0.72 };
    let t = (1.4 * s).max(1.1);
    match idx {
        0 => {
            draw_circle_stroke(buf, w, h, cx, cy - 2.0 * s, 3.2 * s, t, col, alpha);
            draw_line(buf, w, h, cx, cy + 1.5 * s, cx, cy + 5.0 * s, t, col, alpha);
            draw_line(
                buf,
                w,
                h,
                cx - 3.2 * s,
                cy + 5.2 * s,
                cx + 3.2 * s,
                cy + 5.2 * s,
                t,
                col,
                alpha,
            );
        }
        1 => {
            draw_line(
                buf,
                w,
                h,
                cx - 5.5 * s,
                cy - 4.0 * s,
                cx + 5.5 * s,
                cy - 4.0 * s,
                t,
                col,
                alpha,
            );
            draw_line(
                buf,
                w,
                h,
                cx - 5.5 * s,
                cy + 5.0 * s,
                cx + 5.5 * s,
                cy + 5.0 * s,
                t,
                col,
                alpha,
            );
            draw_line(
                buf,
                w,
                h,
                cx - 5.5 * s,
                cy - 4.0 * s,
                cx - 5.5 * s,
                cy + 5.0 * s,
                t,
                col,
                alpha,
            );
            draw_line(
                buf,
                w,
                h,
                cx + 5.5 * s,
                cy - 4.0 * s,
                cx + 5.5 * s,
                cy + 5.0 * s,
                t,
                col,
                alpha,
            );
            draw_line(
                buf,
                w,
                h,
                cx - 5.5 * s,
                cy - 0.5 * s,
                cx + 5.5 * s,
                cy - 0.5 * s,
                t * 0.85,
                col,
                alpha,
            );
        }
        2 => {
            draw_line(
                buf,
                w,
                h,
                cx - 6.0 * s,
                cy - 4.0 * s,
                cx + 6.0 * s,
                cy - 4.0 * s,
                t,
                col,
                alpha,
            );
            draw_line(
                buf,
                w,
                h,
                cx - 6.0 * s,
                cy + 4.0 * s,
                cx + 6.0 * s,
                cy + 4.0 * s,
                t,
                col,
                alpha,
            );
            draw_line(
                buf,
                w,
                h,
                cx - 6.0 * s,
                cy - 4.0 * s,
                cx - 6.0 * s,
                cy + 4.0 * s,
                t,
                col,
                alpha,
            );
            draw_line(
                buf,
                w,
                h,
                cx + 6.0 * s,
                cy - 4.0 * s,
                cx + 6.0 * s,
                cy + 4.0 * s,
                t,
                col,
                alpha,
            );
            draw_line(
                buf,
                w,
                h,
                cx - 5.5 * s,
                cy - 3.5 * s,
                cx,
                cy + 1.0 * s,
                t * 0.9,
                col,
                alpha,
            );
            draw_line(
                buf,
                w,
                h,
                cx + 5.5 * s,
                cy - 3.5 * s,
                cx,
                cy + 1.0 * s,
                t * 0.9,
                col,
                alpha,
            );
        }
        3 => {
            draw_circle_stroke(buf, w, h, cx, cy, 5.5 * s, t, col, alpha);
            draw_circle_fill(buf, w, h, cx, cy, 1.9 * s, col, alpha);
        }
        4 => {
            draw_line(
                buf,
                w,
                h,
                cx - 4.5 * s,
                cy - 4.0 * s,
                cx + 4.5 * s,
                cy - 4.0 * s,
                t,
                col,
                alpha,
            );
            draw_line(buf, w, h, cx - 4.5 * s, cy, cx + 4.5 * s, cy, t, col, alpha);
            draw_line(
                buf,
                w,
                h,
                cx - 4.5 * s,
                cy + 4.0 * s,
                cx + 1.5 * s,
                cy + 4.0 * s,
                t,
                col,
                alpha,
            );
        }
        5 => {
            draw_line(buf, w, h, cx - 6.0 * s, cy, cx - 2.6 * s, cy, t, col, alpha);
            draw_line(buf, w, h, cx - 2.6 * s, cy, cx - 0.8 * s, cy - 4.5 * s, t, col, alpha);
            draw_line(
                buf,
                w,
                h,
                cx - 0.8 * s,
                cy - 4.5 * s,
                cx + 1.4 * s,
                cy + 4.5 * s,
                t,
                col,
                alpha,
            );
            draw_line(buf, w, h, cx + 1.4 * s, cy + 4.5 * s, cx + 3.0 * s, cy, t, col, alpha);
            draw_line(buf, w, h, cx + 3.0 * s, cy, cx + 6.0 * s, cy, t, col, alpha);
        }
        _ => {
            draw_circle_stroke(buf, w, h, cx, cy, 3.8 * s, t, col, alpha);
            draw_circle_fill(buf, w, h, cx, cy, 1.4 * s, col, alpha);
            for k in 0..6 {
                let ang = (k as f32) * std::f32::consts::PI / 3.0;
                draw_line(
                    buf,
                    w,
                    h,
                    cx + ang.cos() * 4.5 * s,
                    cy + ang.sin() * 4.5 * s,
                    cx + ang.cos() * 6.2 * s,
                    cy + ang.sin() * 6.2 * s,
                    t * 0.9,
                    col,
                    alpha,
                );
            }
        }
    }
}

fn draw_panel(
    buf: &mut [u8],
    w: usize,
    h: usize,
    x0: f32,
    y0: f32,
    pw: f32,
    ph: f32,
    radius: f32,
    border_col: (u8, u8, u8),
    border_a: f32,
    panel_opacity: f32,
) {
    let cx = x0 + pw * 0.5;
    let cy = y0 + ph * 0.5;
    let hw = (pw * 0.5 - 0.5).max(1.0);
    let hh = (ph * 0.5 - 0.5).max(1.0);
    let r = radius.min(hw).min(hh);
    let ix0 = x0.floor().max(0.0) as i32;
    let ix1 = (x0 + pw).ceil().min(w as f32) as i32;
    let iy0 = y0.floor().max(0.0) as i32;
    let iy1 = (y0 + ph).ceil().min(h as f32) as i32;

    for py in iy0..iy1 {
        let top_grad = (1.0 - ((py as f32 - y0) / ph.max(1.0)) * 2.8).clamp(0.0, 1.0);
        for px in ix0..ix1 {
            let dist = rounded_rect_sdf(px as f32 + 0.5, py as f32 + 0.5, cx, cy, hw, hh, r);
            if dist > 0.7 {
                continue;
            }
            let cov = (0.5 - dist).clamp(0.0, 1.0);
            blend_px(buf, w, h, px, py, 12, 12, 16, panel_opacity * cov);
            if top_grad > 0.01 {
                blend_px(buf, w, h, px, py, 255, 255, 255, 0.08 * top_grad * cov);
            }
            let ring_dist = (dist + 0.5).abs() - 0.55;
            if ring_dist <= 0.6 {
                let rcov = (0.5 - ring_dist).clamp(0.0, 1.0);
                blend_px(
                    buf,
                    w,
                    h,
                    px,
                    py,
                    border_col.0,
                    border_col.1,
                    border_col.2,
                    border_a * rcov,
                );
            }
        }
    }
}

fn render_dock(d: &mut LiveDock) {
    let wa = primary_work_area();
    let scale = window_dpi_scale(d.hwnd);
    let s = scale as f32;
    let t = d.morph;
    let wt = d.wing;

    let dot_w = 28.0 * s;
    let dot_h = 28.0 * s;
    let pill_w = 48.0 * s;
    let pill_h = 240.0 * s;
    let anim_pill_w = (dot_w + (pill_w - dot_w) * t).max(20.0);
    let anim_pill_h = (dot_h + (pill_h - dot_h) * t).max(20.0);

    // Optional leftward wing extending seamlessly from the pill (Voice waveform strip)
    let wing_gap = if wt > 0.01 { 8.0 * s } else { 0.0 };
    let wing_w = (176.0 * s * wt).max(0.0);
    let total_w = (anim_pill_w + wing_gap + wing_w).ceil() as i32;
    let total_h = anim_pill_h.ceil() as i32;

    let right_edge = wa.right - frame::logical_to_physical(RIGHT_MARGIN_PX as f64, scale).round() as i32;
    let clear = frame::logical_to_physical(TASKBAR_CLEARANCE_PX as f64, scale).round() as i32;
    let win_x = right_edge - total_w;
    let max_y = (wa.bottom - clear - total_h).max(wa.top);
    // Keep anchor_center_y rock-solid so the pill NEVER jumps up on hover!
    let win_y = (d.anchor_center_y - total_h / 2).clamp(wa.top, max_y);

    let w = total_w.max(1) as usize;
    let h = total_h.max(1) as usize;
    let needed = w * h * 4;
    if d.pixels.len() != needed {
        d.pixels.resize(needed, 0);
    }
    d.pixels.fill(0);

    let accent = d.accent.rgb();
    let (br, bg, bb, ba) = if !matches!(d.accent, DockAccent::Idle) {
        (accent.0, accent.1, accent.2, 0.62)
    } else {
        (255, 255, 255, 0.30)
    };

    // Draw the right-edge pill / orb anchored flush to the right of our canvas.
    let pill_x0 = (w as f32) - anim_pill_w;
    let r_dot = anim_pill_w.min(anim_pill_h) * 0.5 - 0.5;
    let r_pill = 24.0 * s;
    let radius = r_dot + (r_pill - r_dot) * t.clamp(0.0, 1.0);
    draw_panel(
        &mut d.pixels,
        w,
        h,
        pill_x0,
        0.0,
        anim_pill_w,
        anim_pill_h,
        radius,
        (br, bg, bb),
        ba,
        d.panel_opacity,
    );

    // Draw extending Voice/Activity wing straight out to the left of the pill!
    if wing_w > 16.0 {
        let wing_h = (52.0 * s).min(anim_pill_h);
        let wing_y0 = (anim_pill_h - wing_h) * 0.5;
        draw_panel(
            &mut d.pixels,
            w,
            h,
            0.0,
            wing_y0,
            wing_w,
            wing_h,
            18.0 * s,
            (br, bg, bb),
            ba,
            d.panel_opacity,
        );
        // Live reactive waveform bars driven by actual microphone RMS level!
        let bar_alpha = ((wt - 0.25) / 0.6).clamp(0.0, 1.0);
        if bar_alpha > 0.02 {
            let count = 9;
            let mid_x = wing_w * 0.5;
            let mid_y = wing_y0 + wing_h * 0.5;
            let spacing = 10.5 * s;
            let amp = if matches!(d.accent, DockAccent::Listening) {
                (d.mic_level * 14.0).clamp(0.06, 1.0)
            } else {
                0.28 // subtle calm breathing bar while Thinking/Working
            };
            for i in 0..count {
                let offset = i as f32 - (count as f32 - 1.0) * 0.5;
                let bx = mid_x + offset * spacing;
                let shape = 0.55 + 0.45 * (d.pulse + i as f32 * 0.85).sin();
                let env = 1.0 - (offset.abs() / 5.0).min(0.72);
                let bh = (22.0 * s * amp * shape * env).max(3.0 * s);
                draw_line(
                    &mut d.pixels,
                    w,
                    h,
                    bx,
                    mid_y - bh * 0.5,
                    bx,
                    mid_y + bh * 0.5,
                    3.0 * s,
                    accent,
                    0.92 * bar_alpha,
                );
            }
        }
    }

    // Idle glowing orb dot (fades out as pill expands)
    let dot_fade = (1.0 - t * 2.8).clamp(0.0, 1.0);
    if dot_fade > 0.02 {
        let pulse_boost = if matches!(d.accent, DockAccent::Listening | DockAccent::Working) {
            1.0 + d.pulse.sin() * 0.22
        } else {
            1.0
        };
        let dcx = pill_x0 + anim_pill_w * 0.5;
        let dcy = anim_pill_h * 0.5;
        draw_circle_fill(
            &mut d.pixels,
            w,
            h,
            dcx,
            dcy,
            7.2 * s * pulse_boost,
            accent,
            0.24 * dot_fade,
        );
        draw_circle_fill(&mut d.pixels, w, h, dcx, dcy, 4.2 * s, accent, 0.96 * dot_fade);
    }

    // 7 minimalist outline icons inside the vertical pill (fades in smoothly)
    let icons_fade = ((t - 0.25) / 0.55).clamp(0.0, 1.0);
    if icons_fade > 0.02 {
        let pad = anim_pill_h * 0.04;
        let slot_h = (anim_pill_h - pad * 2.0) / PILL_ICON_COUNT as f32;
        let icx = pill_x0 + anim_pill_w * 0.5;
        for idx in 0..PILL_ICON_COUNT {
            let icy = pad + slot_h * (idx as f32 + 0.5);
            let is_hov = d.hovered_icon == Some(idx);
            let icon_scale = if is_hov { s * 1.16 } else { s };
            if is_hov || idx == 0 {
                let bg_a = (if is_hov { 0.18 } else { 0.12 }) * icons_fade;
                let bg_col = if idx == 0 { accent } else { (255, 255, 255) };
                draw_circle_fill(
                    &mut d.pixels,
                    w,
                    h,
                    icx,
                    icy,
                    14.0 * icon_scale.min(s * 1.08),
                    bg_col,
                    bg_a,
                );
            }
            draw_pill_icon(
                &mut d.pixels,
                w,
                h,
                idx,
                icx,
                icy,
                icon_scale,
                accent,
                icons_fade,
                is_hov,
            );
        }
    }

    // Atomic single kernel call: UpdateLayeredWindow moves, resizes, AND composites!
    // (No redundant SetWindowPos right after, which caused flicker & lag!)
    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = ptr::null_mut();
        if let Ok(dib) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            if !bits.is_null() {
                ptr::copy_nonoverlapping(d.pixels.as_ptr(), bits as *mut u8, d.pixels.len());
            }
            let old = SelectObject(mem_dc, dib.into());
            let dst = POINT { x: win_x, y: win_y };
            let sz = SIZE {
                cx: w as i32,
                cy: h as i32,
            };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                d.hwnd,
                Some(screen_dc),
                Some(&dst),
                Some(&sz),
                Some(mem_dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(mem_dc, old);
            let _ = DeleteObject(dib.into());
        }
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
}

extern "system" fn dock_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEMOVE => {
            LIVE_DOCK.with(|cell| {
                if let Some(d) = cell.borrow_mut().as_mut() {
                    if !d.tracking_leave {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        unsafe {
                            let _ = TrackMouseEvent(&mut tme);
                        }
                        d.tracking_leave = true;
                    }
                    let mut cur = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut cur);
                    }
                    if d.dragging {
                        let dy = cur.y - d.drag_start_y;
                        if d.drag_moved || dy.abs() > 10 {
                            d.drag_moved = true;
                            let wa = primary_work_area();
                            d.anchor_center_y = (d.drag_start_anchor_y + dy).clamp(wa.top + 32, wa.bottom - 32);
                            d.machine.drag_to_y(d.anchor_center_y, wa);
                            render_dock(d);
                        }
                    } else {
                        let now = now_ms(d.start_ms);
                        d.machine.on_pointer_enter(now);
                        if matches!(d.machine.state(), DockState::HoverPill) {
                            let local_y = (lp.0 as i32 >> 16) as i16 as i32;
                            let scale = window_dpi_scale(hwnd) as f32;
                            let next_hov = icon_index_at(local_y, (240.0 * scale).round() as i32);
                            if next_hov != d.hovered_icon {
                                d.hovered_icon = next_hov;
                                render_dock(d);
                            }
                        }
                        sync_dock_timer(d);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            LIVE_DOCK.with(|cell| {
                if let Some(d) = cell.borrow_mut().as_mut() {
                    d.tracking_leave = false;
                    d.hovered_icon = None;
                    let now = now_ms(d.start_ms);
                    d.machine.on_pointer_leave(now);
                    sync_dock_timer(d);
                }
            });
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_DOCK_TICK => {
            LIVE_DOCK.with(|cell| {
                if let Some(d) = cell.borrow_mut().as_mut() {
                    let now_inst = std::time::Instant::now();
                    let dt = now_inst.duration_since(d.last_tick).as_secs_f32().clamp(0.004, 0.032);
                    d.last_tick = now_inst;

                    let now = now_ms(d.start_ms);
                    let state_changed = d.machine.on_tick(now);
                    if state_changed {
                        d.morph_target = if matches!(d.machine.state(), DockState::HoverPill) {
                            1.0
                        } else {
                            0.0
                        };
                    }
                    let moved_m = step_spring(&mut d.morph, &mut d.morph_vel, d.morph_target, dt);
                    let moved_w = step_spring(&mut d.wing, &mut d.wing_vel, d.wing_target, dt);
                    let pulsing = matches!(d.accent, DockAccent::Listening | DockAccent::Working);
                    if pulsing {
                        d.pulse += dt * 7.2;
                    }
                    if state_changed || moved_m || moved_w || pulsing {
                        render_dock(d);
                    }
                    sync_dock_timer(d);
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            LIVE_DOCK.with(|cell| {
                if let Some(d) = cell.borrow_mut().as_mut() {
                    let mut cur = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut cur);
                        SetCapture(hwnd);
                    }
                    d.dragging = true;
                    d.drag_moved = false;
                    d.drag_start_y = cur.y;
                    d.drag_start_anchor_y = d.anchor_center_y;
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let action: Option<(HWND, u32, usize)> = LIVE_DOCK.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let d = borrow.as_mut()?;
                if !d.dragging {
                    return None;
                }
                d.dragging = false;
                unsafe {
                    let _ = ReleaseCapture();
                }
                if d.drag_moved {
                    return None;
                }
                let idx = match d.machine.state() {
                    DockState::IdleDot => 0,
                    _ => {
                        let local_y = (lp.0 as i32 >> 16) as i16 as i32;
                        let scale = window_dpi_scale(hwnd) as f32;
                        icon_index_at(local_y, (240.0 * scale).round() as i32).unwrap_or(0)
                    }
                };
                Some((d.parent, d.msg_action, idx))
            });
            if let Some((parent, msg_action, idx)) = action {
                unsafe {
                    let _ = PostMessageW(Some(parent), msg_action, WPARAM(idx), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// Create, position, exclude from capture, and show the native right-edge
/// obsidian-glass A.R.G.U.S. dock window (`28×28` dot → `48×240` hover pill).
pub fn create_dock_window(parent: HWND, msg_action: u32) -> Result<HWND, String> {
    let class_name = w!("ArgusRightDock");
    // SAFETY: registering a process-local window class and creating a layered
    // topmost non-activating dock window on the UI thread.
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(dock_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let ex_style = WINDOW_EX_STYLE(DOCK_EX_STYLE.0 | WS_EX_LAYERED.0);
        CreateWindowExW(
            ex_style,
            class_name,
            w!("ARGUS Dock"),
            DOCK_STYLE,
            0,
            0,
            28,
            28,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW(ArgusRightDock): {e}"))?
    };

    apply_capture_exclusion(hwnd, true)?;

    let wa = primary_work_area();
    let now = std::time::Instant::now();
    let mut dock = LiveDock {
        hwnd,
        parent,
        msg_action,
        machine: DockMachine::new(DockConfig::default()),
        accent: DockAccent::Idle,
        panel_opacity: 0.82,
        hovered_icon: None,
        anchor_center_y: (wa.top + wa.bottom) / 2,
        morph: 0.0,
        morph_vel: 0.0,
        morph_target: 0.0,
        wing: 0.0,
        wing_vel: 0.0,
        wing_target: 0.0,
        pulse: 0.0,
        mic_level: 0.0,
        pixels: Vec::new(),
        dragging: false,
        drag_moved: false,
        drag_start_y: 0,
        drag_start_anchor_y: (wa.top + wa.bottom) / 2,
        start_ms: now,
        last_tick: now,
        tracking_leave: false,
    };
    render_dock(&mut dock);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    LIVE_DOCK.with(|cell| {
        *cell.borrow_mut() = Some(dock);
    });
    Ok(hwnd)
}

/// Current right-edge dock anchor coordinates `(right_edge_x, center_y)` for
/// positioning anchored windows flush beside the pill instead of top-left.
pub fn dock_anchor_pos() -> (i32, i32) {
    let wa = primary_work_area();
    LIVE_DOCK.with(|cell| {
        if let Some(d) = cell.borrow().as_ref() {
            let scale = window_dpi_scale(d.hwnd);
            let pill_w = frame::logical_to_physical(48.0 + RIGHT_MARGIN_PX as f64 + 8.0, scale).round() as i32;
            (wa.right - pill_w, d.anchor_center_y)
        } else {
            (wa.right - 64, (wa.top + wa.bottom) / 2)
        }
    })
}

/// Update the real WASAPI microphone RMS level driving the waveform bars.
pub fn set_dock_mic_level(level: f32) {
    LIVE_DOCK.with(|cell| {
        if let Some(d) = cell.borrow_mut().as_mut() {
            let target = level.clamp(0.0, 1.0);
            // Fast attack, smooth decay so bars react immediately to speech.
            let k = if target > d.mic_level { 0.55 } else { 0.18 };
            d.mic_level += (target - d.mic_level) * k;
        }
    });
}

/// Update the state accent color and inline extending waveform wing on the
/// right-edge dock (zero popups!).
pub fn set_dock_accent(accent: DockAccent, theme: &str, smoke: u16) {
    LIVE_DOCK.with(|cell| {
        if let Some(d) = cell.borrow_mut().as_mut() {
            let want_wing = if matches!(accent, DockAccent::Listening | DockAccent::Working) {
                1.0
            } else {
                0.0
            };
            let opacity = match theme {
                "black" => 1.0,
                "clear" => 0.35,
                _ => f32::from(smoke.clamp(35, 96)) / 100.0,
            };
            if d.accent != accent || (d.wing_target - want_wing).abs() > 0.01 || d.panel_opacity != opacity {
                d.panel_opacity = opacity;
                d.accent = accent;
                d.wing_target = want_wing;
                d.last_tick = std::time::Instant::now();
                render_dock(d);
                sync_dock_timer(d);
            }
        }
    });
}

/// Event-driven JSON payloads delivered to the WebView2 UI via
/// `PostWebMessageAsJson` (zero polling).
#[derive(Debug, Clone, PartialEq)]
pub enum DockEvent {
    StateChanged {
        state: &'static str,
        visible: bool,
    },
    ThemeChanged {
        mode: &'static str,
        smoke_opacity: f32,
    },
    Transcript {
        text: String,
        tier: Option<String>,
        done: bool,
    },
    SafetyPrompt {
        id: String,
        summary: String,
    },
    SettingUpdated {
        key: String,
        value: serde_json::Value,
    },
}

impl DockEvent {
    /// Serialize this event as a JSON string ready for `PostWebMessageAsJson`.
    pub fn to_json(&self) -> String {
        let value = match self {
            Self::StateChanged { state, visible } => json!({
                "type": "state_changed",
                "state": state,
                "visible": visible,
            }),
            Self::ThemeChanged { mode, smoke_opacity } => json!({
                "type": "theme_changed",
                "mode": mode,
                "smoke_opacity": smoke_opacity,
            }),
            Self::Transcript { text, tier, done } => json!({
                "type": "transcript",
                "text": text,
                "tier": tier,
                "done": done,
            }),
            Self::SafetyPrompt { id, summary } => json!({
                "type": "safety_prompt",
                "id": id,
                "summary": summary,
            }),
            Self::SettingUpdated { key, value } => json!({
                "type": "setting_updated",
                "key": key,
                "value": value,
            }),
        };
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uses the layered window's own BGRA buffer. Capture exclusion remains
    /// enabled even during the opt-in Windows desktop tests.
    #[test]
    fn native_dock_renders_the_status_colors_and_returns_to_white() {
        if std::env::var_os("FREEFALL_WINDOWS_E2E").is_none() {
            return;
        }
        use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

        let hwnd = create_dock_window(HWND::default(), 0).unwrap();
        for (accent, expected) in [
            (DockAccent::Idle, [255u8, 255, 255]),
            (DockAccent::Listening, [56, 189, 248]),
            (DockAccent::Working, [167, 139, 250]),
            (DockAccent::Danger, [239, 68, 68]),
            (DockAccent::Idle, [255, 255, 255]),
        ] {
            set_dock_accent(accent, "smoke", 82);
            LIVE_DOCK.with(|cell| {
                let guard = cell.borrow();
                let d = guard.as_ref().unwrap();
                let side = (d.pixels.len() as f64 / 4.0).sqrt() as usize;
                let index = (side / 2 * side + side / 2) * 4;
                let pixel = &d.pixels[index..index + 4];
                let actual = [pixel[2], pixel[1], pixel[0]];
                assert!(pixel[3] >= 250);
                // The white/colored dot is composited over the smoked panel.
                assert!(
                    actual.iter().zip(expected).all(|(x, y)| x.abs_diff(y) <= 12),
                    "{accent:?} {actual:?}"
                );
            });
        }
        LIVE_DOCK.with(|cell| cell.borrow_mut().take());
        // SAFETY: our test thread created this window and owns its lifetime.
        unsafe { DestroyWindow(hwnd).unwrap() };
    }

    #[test]
    fn dock_style_flags_include_topmost_toolwindow_noactivate_and_popup() {
        assert_ne!(DOCK_EX_STYLE.0 & WS_EX_TOPMOST.0, 0);
        assert_ne!(DOCK_EX_STYLE.0 & WS_EX_TOOLWINDOW.0, 0);
        assert_ne!(DOCK_EX_STYLE.0 & WS_EX_NOACTIVATE.0, 0);
        assert_eq!(DOCK_STYLE, WS_POPUP);
    }

    #[test]
    fn dock_event_serializes_all_variants_to_json() {
        let state: serde_json::Value = serde_json::from_str(
            &DockEvent::StateChanged {
                state: "pill",
                visible: true,
            }
            .to_json(),
        )
        .unwrap();
        assert_eq!(
            state,
            json!({
                "type": "state_changed",
                "state": "pill",
                "visible": true,
            })
        );

        let theme: serde_json::Value = serde_json::from_str(
            &DockEvent::ThemeChanged {
                mode: "glass",
                smoke_opacity: 0.82,
            }
            .to_json(),
        )
        .unwrap();
        assert_eq!(theme["type"], "theme_changed");
        assert_eq!(theme["mode"], "glass");
        let opacity = theme["smoke_opacity"].as_f64().unwrap();
        assert!((opacity - 0.82).abs() < 1e-6);

        let transcript: serde_json::Value = serde_json::from_str(
            &DockEvent::Transcript {
                text: "Open Gmail".into(),
                tier: Some("fast".into()),
                done: false,
            }
            .to_json(),
        )
        .unwrap();
        assert_eq!(transcript["type"], "transcript");
        assert_eq!(transcript["text"], "Open Gmail");
        assert_eq!(transcript["tier"], "fast");
        assert_eq!(transcript["done"], false);

        let transcript_no_tier: serde_json::Value = serde_json::from_str(
            &DockEvent::Transcript {
                text: "Hi".into(),
                tier: None,
                done: true,
            }
            .to_json(),
        )
        .unwrap();
        assert!(transcript_no_tier["tier"].is_null());

        let safety: serde_json::Value = serde_json::from_str(
            &DockEvent::SafetyPrompt {
                id: "req-1".into(),
                summary: "Send email".into(),
            }
            .to_json(),
        )
        .unwrap();
        assert_eq!(
            safety,
            json!({
                "type": "safety_prompt",
                "id": "req-1",
                "summary": "Send email",
            })
        );

        let setting: serde_json::Value = serde_json::from_str(
            &DockEvent::SettingUpdated {
                key: "quiet_startup".into(),
                value: json!(true),
            }
            .to_json(),
        )
        .unwrap();
        assert_eq!(
            setting,
            json!({
                "type": "setting_updated",
                "key": "quiet_startup",
                "value": true,
            })
        );
    }
}
