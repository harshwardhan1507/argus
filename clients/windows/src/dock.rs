//! OS-neutral right-edge floating dock state machine and pixel geometry.
//!
//! All layout constants are defined at the standard 96 DPI logical baseline
//! and scaled to physical pixels via [`crate::frame::logical_to_physical`].

use crate::frame::logical_to_physical;

/// Distance from the right edge of the work area (logical px).
pub const RIGHT_MARGIN_PX: i32 = 8;
/// Horizontal gap between the hover pill and an open flyout panel (logical px).
pub const FLYOUT_GAP_PX: i32 = 8;
/// Minimum clearance preserved above the taskbar / bottom work-area edge (logical px).
pub const TASKBAR_CLEARANCE_PX: i32 = 12;
/// Pointer hover dwell duration before expanding `IdleDot` -> `HoverPill`.
pub const HOVER_DWELL_MS: u64 = 120;
/// Pointer leave debounce duration before collapsing `HoverPill` -> `IdleDot`.
pub const HOVER_LEAVE_DEBOUNCE_MS: u64 = 300;

/// Logical `(width, height, corner_radius)` specs at 96 DPI.
pub const IDLE_DOT_SIZE: (i32, i32) = (28, 28);
pub const IDLE_DOT_RADIUS: i32 = 14;

pub const HOVER_PILL_SIZE: (i32, i32) = (48, 240);
pub const HOVER_PILL_RADIUS: i32 = 24;

pub const ACTIVE_VOICE_SIZE: (i32, i32) = (260, 56);
pub const ACTIVE_VOICE_RADIUS: i32 = 18;

pub const FLYOUT_PANEL_SIZE: (i32, i32) = (360, 440);
pub const FLYOUT_PANEL_RADIUS: i32 = 18;

pub const SAFETY_CARD_SIZE: (i32, i32) = (320, 120);
pub const SAFETY_CARD_RADIUS: i32 = 16;

pub const SETTINGS_WINDOW_SIZE: (i32, i32) = (780, 560);
pub const SETTINGS_WINDOW_RADIUS: i32 = 18;

/// Monitor work area in physical pixels (excluding the taskbar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl WorkArea {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn width(&self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    pub const fn height(&self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }

    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// Tight HWND rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn right(&self) -> i32 {
        self.x.saturating_add(self.width)
    }

    pub const fn bottom(&self) -> i32 {
        self.y.saturating_add(self.height)
    }
}

/// Visual surface theme for the dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    Black,
    #[default]
    Glass,
    ClearGlass,
}

/// Modules exposed on the hover pill / flyout panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DockModule {
    Voice,
    Calendar,
    Gmail,
    GitHub,
    Notes,
    Activity,
    Settings,
}

/// Current presentation state of the floating dock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockState {
    IdleDot,
    HoverPill,
    ActiveVoice,
    FlyoutPanel(DockModule),
    SafetyCard,
    SettingsWindow,
}

impl DockState {
    /// Logical `(width, height)` at 96 DPI.
    pub const fn size_logical(self) -> (i32, i32) {
        match self {
            DockState::IdleDot => IDLE_DOT_SIZE,
            DockState::HoverPill => HOVER_PILL_SIZE,
            DockState::ActiveVoice => ACTIVE_VOICE_SIZE,
            DockState::FlyoutPanel(_) => FLYOUT_PANEL_SIZE,
            DockState::SafetyCard => SAFETY_CARD_SIZE,
            DockState::SettingsWindow => SETTINGS_WINDOW_SIZE,
        }
    }

    /// Logical corner radius at 96 DPI.
    pub const fn corner_radius_logical(self) -> i32 {
        match self {
            DockState::IdleDot => IDLE_DOT_RADIUS,
            DockState::HoverPill => HOVER_PILL_RADIUS,
            DockState::ActiveVoice => ACTIVE_VOICE_RADIUS,
            DockState::FlyoutPanel(_) => FLYOUT_PANEL_RADIUS,
            DockState::SafetyCard => SAFETY_CARD_RADIUS,
            DockState::SettingsWindow => SETTINGS_WINDOW_RADIUS,
        }
    }
}

/// User-configurable dock preferences and layout parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct DockConfig {
    pub right_margin: i32,
    pub flyout_gap: i32,
    pub hover_dwell_ms: u64,
    pub hover_leave_ms: u64,
    pub fullscreen_autohide: bool,
    pub quiet_startup: bool,
    pub smoke_opacity: f32,
    pub theme: ThemeMode,
    pub anchor_y_ratio: f32,
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            right_margin: RIGHT_MARGIN_PX,
            flyout_gap: FLYOUT_GAP_PX,
            hover_dwell_ms: HOVER_DWELL_MS,
            hover_leave_ms: HOVER_LEAVE_DEBOUNCE_MS,
            fullscreen_autohide: true,
            quiet_startup: true,
            smoke_opacity: 0.82,
            theme: ThemeMode::Glass,
            anchor_y_ratio: 0.5,
        }
    }
}

fn scale_px(logical: i32, dpi_scale: f64) -> i32 {
    logical_to_physical(logical as f64, dpi_scale).round() as i32
}

/// Deterministic, OS-neutral state machine for the floating dock.
#[derive(Debug, Clone)]
pub struct DockMachine {
    pub state: DockState,
    pub hovering: bool,
    pub pending_expand_at_ms: Option<u64>,
    pub pending_collapse_at_ms: Option<u64>,
    pub fullscreen: bool,
    pub config: DockConfig,
}

impl DockMachine {
    /// Creates a new dock machine starting in [`DockState::IdleDot`].
    pub fn new(config: DockConfig) -> Self {
        Self {
            state: DockState::IdleDot,
            hovering: false,
            pending_expand_at_ms: None,
            pending_collapse_at_ms: None,
            fullscreen: false,
            config,
        }
    }

    /// Current dock presentation state.
    pub fn state(&self) -> DockState {
        self.state
    }

    /// Pointer entered the dock hit region.
    ///
    /// Cancels any pending collapse (handling mid-collapse re-entry cleanly)
    /// and schedules expansion after `hover_dwell_ms` when idle.
    pub fn on_pointer_enter(&mut self, now_ms: u64) {
        self.hovering = true;
        self.pending_collapse_at_ms = None;
        if self.state == DockState::IdleDot && self.pending_expand_at_ms.is_none() {
            self.pending_expand_at_ms = Some(now_ms.saturating_add(self.config.hover_dwell_ms));
        }
    }

    /// Pointer left the dock hit region.
    ///
    /// Cancels any pending expansion and schedules collapse after
    /// `hover_leave_ms` when showing the hover pill.
    pub fn on_pointer_leave(&mut self, now_ms: u64) {
        self.hovering = false;
        self.pending_expand_at_ms = None;
        if self.state == DockState::HoverPill && self.pending_collapse_at_ms.is_none() {
            self.pending_collapse_at_ms = Some(now_ms.saturating_add(self.config.hover_leave_ms));
        }
    }

    /// Advances scheduled hover timers.
    ///
    /// Returns `true` if the state transitioned, allowing the caller to stop
    /// ticking whenever [`Self::needs_tick`] is `false` (zero frames at rest).
    pub fn on_tick(&mut self, now_ms: u64) -> bool {
        if let Some(at) = self.pending_expand_at_ms
            && now_ms >= at
        {
            self.pending_expand_at_ms = None;
            if self.state == DockState::IdleDot && self.hovering {
                self.state = DockState::HoverPill;
                return true;
            }
        }

        if let Some(at) = self.pending_collapse_at_ms
            && now_ms >= at
        {
            self.pending_collapse_at_ms = None;
            if self.state == DockState::HoverPill && !self.hovering {
                self.state = DockState::IdleDot;
                return true;
            }
        }

        false
    }

    /// Toggles `ActiveVoice` <-> `IdleDot`. Never blocked by fullscreen.
    ///
    /// An active `SafetyCard` is preserved so the user cannot accidentally
    /// dismiss a pending confirmation via the voice hotkey.
    pub fn on_hotkey_activate(&mut self) {
        self.clear_timers();
        match self.state {
            DockState::ActiveVoice => self.state = DockState::IdleDot,
            DockState::SafetyCard => {}
            DockState::IdleDot | DockState::HoverPill | DockState::FlyoutPanel(_) | DockState::SettingsWindow => {
                self.state = DockState::ActiveVoice
            }
        }
    }

    /// Displays the safety confirmation card.
    pub fn on_safety_prompt(&mut self) {
        self.clear_timers();
        self.state = DockState::SafetyCard;
    }

    /// Resolves a safety confirmation card and returns to `IdleDot`.
    pub fn on_safety_resolve(&mut self, _approved: bool) {
        self.clear_timers();
        if self.state == DockState::SafetyCard {
            self.state = DockState::IdleDot;
        }
    }

    /// Opens the requested flyout module (or settings window for [`DockModule::Settings`]).
    pub fn on_open_flyout(&mut self, module: DockModule) {
        self.clear_timers();
        self.state = match module {
            DockModule::Settings => DockState::SettingsWindow,
            other => DockState::FlyoutPanel(other),
        };
    }

    /// Opens the centered settings window.
    pub fn on_open_settings(&mut self) {
        self.clear_timers();
        self.state = DockState::SettingsWindow;
    }

    /// Handles Escape: dismisses any transient or expanded state back to `IdleDot`.
    pub fn on_escape(&mut self) {
        self.clear_timers();
        self.state = DockState::IdleDot;
    }

    /// Updates whether a fullscreen application is currently active.
    ///
    /// When `fullscreen_autohide` is enabled, `HoverPill` collapses to `IdleDot`.
    pub fn set_fullscreen(&mut self, fullscreen: bool) {
        self.fullscreen = fullscreen;
        if fullscreen && self.config.fullscreen_autohide {
            match self.state {
                DockState::IdleDot => self.clear_timers(),
                DockState::HoverPill => {
                    self.clear_timers();
                    self.state = DockState::IdleDot;
                }
                DockState::ActiveVoice
                | DockState::FlyoutPanel(_)
                | DockState::SafetyCard
                | DockState::SettingsWindow => {}
            }
        }
    }

    /// Whether the dock should be rendered on screen right now.
    pub fn is_visible(&self) -> bool {
        if self.fullscreen && self.config.fullscreen_autohide {
            return !matches!(self.state, DockState::IdleDot | DockState::HoverPill);
        }
        true
    }

    /// Returns `true` only while a hover dwell or collapse debounce timer is armed.
    pub fn needs_tick(&self) -> bool {
        self.pending_expand_at_ms.is_some() || self.pending_collapse_at_ms.is_some()
    }

    /// Updates `anchor_y_ratio` from a vertical drag position in physical pixels,
    /// clamped inside the safe work area (above taskbar clearance).
    pub fn drag_to_y(&mut self, y: i32, work_area: WorkArea) {
        let min_y = work_area.top;
        let max_y = work_area.bottom.saturating_sub(TASKBAR_CLEARANCE_PX).max(min_y);
        let span = max_y.saturating_sub(min_y);
        let ratio = if span <= 0 {
            0.5
        } else {
            ((y.clamp(min_y, max_y) - min_y) as f32) / (span as f32)
        };
        self.config.anchor_y_ratio = ratio.clamp(0.0, 1.0);
    }

    /// Computes the exact tight HWND rectangle in physical pixels for the current
    /// state, scaled by `dpi_scale` via [`logical_to_physical`] and clamped inside
    /// `work_area` with [`TASKBAR_CLEARANCE_PX`] above the bottom edge.
    pub fn rect(&self, work_area: WorkArea, dpi_scale: f64) -> Rect {
        let (lw, lh) = self.state.size_logical();
        let width = scale_px(lw, dpi_scale);
        let height = scale_px(lh, dpi_scale);
        let margin = scale_px(self.config.right_margin, dpi_scale);
        let gap = scale_px(self.config.flyout_gap, dpi_scale);
        let clearance = scale_px(TASKBAR_CLEARANCE_PX, dpi_scale);

        let safe_bottom = work_area.bottom.saturating_sub(clearance).max(work_area.top);
        let safe_height = safe_bottom.saturating_sub(work_area.top);

        let ratio = if self.config.anchor_y_ratio.is_finite() {
            self.config.anchor_y_ratio.clamp(0.0, 1.0) as f64
        } else {
            0.5
        };

        let clamp_y = |raw_y: i32| -> i32 {
            let max_y = safe_bottom.saturating_sub(height).max(work_area.top);
            raw_y.clamp(work_area.top, max_y)
        };

        let clamp_x = |raw_x: i32| -> i32 {
            let max_x = work_area.right.saturating_sub(width).max(work_area.left);
            raw_x.clamp(work_area.left, max_x)
        };

        let x = match self.state {
            DockState::SettingsWindow => {
                let centered = work_area.left + (work_area.width() - width) / 2;
                clamp_x(centered)
            }
            DockState::FlyoutPanel(_) => {
                let pill_w = scale_px(HOVER_PILL_SIZE.0, dpi_scale);
                clamp_x(work_area.right - margin - pill_w - gap - width)
            }
            DockState::IdleDot | DockState::HoverPill | DockState::ActiveVoice | DockState::SafetyCard => {
                clamp_x(work_area.right - margin - width)
            }
        };

        let y = match self.state {
            DockState::SettingsWindow => {
                let centered = work_area.top + (safe_height - height) / 2;
                clamp_y(centered)
            }
            _ => {
                let anchor_y = work_area.top + (safe_height as f64 * ratio).round() as i32;
                clamp_y(anchor_y - height / 2)
            }
        };

        Rect { x, y, width, height }
    }

    fn clear_timers(&mut self) {
        self.pending_expand_at_ms = None;
        self.pending_collapse_at_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD_WORK_AREA: WorkArea = WorkArea::new(0, 0, 1920, 1032); // 1080p with 48px taskbar

    #[test]
    fn exact_1080p_rects_at_100_percent_dpi() {
        let mut dock = DockMachine::new(DockConfig::default());
        let safe_bottom = HD_WORK_AREA.bottom - TASKBAR_CLEARANCE_PX; // 1020
        let center_y = safe_bottom / 2; // 510

        // IdleDot: 28x28
        let r = dock.rect(HD_WORK_AREA, 1.0);
        assert_eq!(
            r,
            Rect {
                x: 1920 - 8 - 28,
                y: center_y - 14,
                width: 28,
                height: 28,
            }
        );
        assert_eq!(dock.state.corner_radius_logical(), 14);

        // HoverPill: 48x240
        dock.state = DockState::HoverPill;
        let r = dock.rect(HD_WORK_AREA, 1.0);
        assert_eq!(
            r,
            Rect {
                x: 1920 - 8 - 48,
                y: center_y - 120,
                width: 48,
                height: 240,
            }
        );
        assert_eq!(dock.state.corner_radius_logical(), 24);

        // ActiveVoice: 260x56
        dock.state = DockState::ActiveVoice;
        let r = dock.rect(HD_WORK_AREA, 1.0);
        assert_eq!(
            r,
            Rect {
                x: 1920 - 8 - 260,
                y: center_y - 28,
                width: 260,
                height: 56,
            }
        );
        assert_eq!(dock.state.corner_radius_logical(), 18);

        // FlyoutPanel: 360x440 left of hover pill with 8px gap
        dock.state = DockState::FlyoutPanel(DockModule::Notes);
        let r = dock.rect(HD_WORK_AREA, 1.0);
        assert_eq!(
            r,
            Rect {
                x: 1920 - 8 - 48 - 8 - 360,
                y: center_y - 220,
                width: 360,
                height: 440,
            }
        );
        assert_eq!(dock.state.corner_radius_logical(), 18);

        // SafetyCard: 320x120
        dock.state = DockState::SafetyCard;
        let r = dock.rect(HD_WORK_AREA, 1.0);
        assert_eq!(
            r,
            Rect {
                x: 1920 - 8 - 320,
                y: center_y - 60,
                width: 320,
                height: 120,
            }
        );
        assert_eq!(dock.state.corner_radius_logical(), 16);

        // SettingsWindow: 780x560 centered
        dock.state = DockState::SettingsWindow;
        let r = dock.rect(HD_WORK_AREA, 1.0);
        assert_eq!(
            r,
            Rect {
                x: (1920 - 780) / 2,
                y: (safe_bottom - 560) / 2,
                width: 780,
                height: 560,
            }
        );
        assert_eq!(dock.state.corner_radius_logical(), 18);
    }

    #[test]
    fn dpi_scaling_125_and_150_percent() {
        let mut dock = DockMachine::new(DockConfig::default());

        // 125% DPI (120 DPI)
        let r125 = dock.rect(HD_WORK_AREA, 1.25);
        assert_eq!((r125.width, r125.height), (35, 35)); // 28 * 1.25
        assert_eq!(r125.x, 1920 - 10 - 35); // margin 8 * 1.25 = 10

        dock.state = DockState::HoverPill;
        let p125 = dock.rect(HD_WORK_AREA, 1.25);
        assert_eq!((p125.width, p125.height), (60, 300)); // 48x240 * 1.25

        dock.state = DockState::FlyoutPanel(DockModule::GitHub);
        let f125 = dock.rect(HD_WORK_AREA, 1.25);
        assert_eq!((f125.width, f125.height), (450, 550)); // 360x440 * 1.25
        assert_eq!(f125.x, 1920 - 10 - 60 - 10 - 450);

        // 150% DPI (144 DPI)
        dock.state = DockState::IdleDot;
        let r150 = dock.rect(HD_WORK_AREA, 1.5);
        assert_eq!((r150.width, r150.height), (42, 42)); // 28 * 1.5
        assert_eq!(r150.x, 1920 - 12 - 42); // margin 8 * 1.5 = 12

        dock.state = DockState::ActiveVoice;
        let v150 = dock.rect(HD_WORK_AREA, 1.5);
        assert_eq!((v150.width, v150.height), (390, 84)); // 260x56 * 1.5

        dock.state = DockState::SafetyCard;
        let s150 = dock.rect(HD_WORK_AREA, 1.5);
        assert_eq!((s150.width, s150.height), (480, 180)); // 320x120 * 1.5

        dock.state = DockState::SettingsWindow;
        let w150 = dock.rect(HD_WORK_AREA, 1.5);
        assert_eq!((w150.width, w150.height), (1170, 840)); // 780x560 * 1.5
    }

    #[test]
    fn hover_dwell_leave_debounce_and_mid_collapse_reentry() {
        let mut dock = DockMachine::new(DockConfig::default());
        assert!(!dock.needs_tick());

        // Enter at t=0 -> armed for t=120
        dock.on_pointer_enter(0);
        assert!(dock.needs_tick());
        assert!(!dock.on_tick(119));
        assert_eq!(dock.state(), DockState::IdleDot);

        assert!(dock.on_tick(120));
        assert_eq!(dock.state(), DockState::HoverPill);
        assert!(!dock.needs_tick()); // zero frames at rest

        // Leave at t=500 -> armed for collapse at t=800
        dock.on_pointer_leave(500);
        assert!(dock.needs_tick());
        assert!(!dock.on_tick(700));
        assert_eq!(dock.state(), DockState::HoverPill);

        // Mid-collapse re-entry at t=750 cancels collapse and keeps pill open
        dock.on_pointer_enter(750);
        assert!(!dock.needs_tick());
        assert!(!dock.on_tick(1000));
        assert_eq!(dock.state(), DockState::HoverPill);

        // Leave again at t=1200 -> collapses cleanly at t=1500
        dock.on_pointer_leave(1200);
        assert!(dock.needs_tick());
        assert!(!dock.on_tick(1499));
        assert!(dock.on_tick(1500));
        assert_eq!(dock.state(), DockState::IdleDot);
        assert!(!dock.needs_tick());
    }

    #[test]
    fn drag_clamps_to_work_area_and_respects_taskbar_clearance() {
        let mut dock = DockMachine::new(DockConfig::default());
        dock.state = DockState::HoverPill;

        // Drag far above top
        dock.drag_to_y(-500, HD_WORK_AREA);
        assert_eq!(dock.config.anchor_y_ratio, 0.0);
        let top_rect = dock.rect(HD_WORK_AREA, 1.0);
        assert_eq!(top_rect.y, HD_WORK_AREA.top);

        // Drag far below bottom
        dock.drag_to_y(5000, HD_WORK_AREA);
        assert_eq!(dock.config.anchor_y_ratio, 1.0);
        let bottom_rect = dock.rect(HD_WORK_AREA, 1.0);
        assert_eq!(bottom_rect.bottom(), HD_WORK_AREA.bottom - TASKBAR_CLEARANCE_PX);

        // WorkArea helpers
        assert_eq!(HD_WORK_AREA.width(), 1920);
        assert_eq!(HD_WORK_AREA.height(), 1032);
        assert!(HD_WORK_AREA.contains(100, 100));
        assert!(!HD_WORK_AREA.contains(1920, 100));
        assert!(!HD_WORK_AREA.contains(100, 1032));
    }

    #[test]
    fn fullscreen_autohide_and_hotkey_override() {
        let mut dock = DockMachine::new(DockConfig::default());
        assert!(dock.is_visible());

        dock.set_fullscreen(true);
        assert!(!dock.is_visible());

        // Hotkey overrides fullscreen autohide
        dock.on_hotkey_activate();
        assert_eq!(dock.state(), DockState::ActiveVoice);
        assert!(dock.is_visible());

        // Toggling hotkey off returns to hidden IdleDot
        dock.on_hotkey_activate();
        assert_eq!(dock.state(), DockState::IdleDot);
        assert!(!dock.is_visible());

        // Collapses HoverPill when entering fullscreen
        dock.set_fullscreen(false);
        dock.on_pointer_enter(0);
        dock.on_tick(120);
        assert_eq!(dock.state(), DockState::HoverPill);
        assert!(dock.is_visible());
        dock.set_fullscreen(true);
        assert_eq!(dock.state(), DockState::IdleDot);
        assert!(!dock.is_visible());
    }

    #[test]
    fn safety_card_transitions_and_zero_frame_at_rest() {
        let mut dock = DockMachine::new(DockConfig::default());
        assert!(!dock.needs_tick());

        dock.on_open_flyout(DockModule::Gmail);
        assert_eq!(dock.state(), DockState::FlyoutPanel(DockModule::Gmail));
        assert!(!dock.needs_tick());

        dock.on_safety_prompt();
        assert_eq!(dock.state(), DockState::SafetyCard);
        assert!(!dock.needs_tick());

        // Hotkey does not dismiss pending safety card
        dock.on_hotkey_activate();
        assert_eq!(dock.state(), DockState::SafetyCard);

        // Approve resolves back to IdleDot
        dock.on_safety_resolve(true);
        assert_eq!(dock.state(), DockState::IdleDot);
        assert!(!dock.needs_tick());

        // Escape dismisses SafetyCard too
        dock.on_safety_prompt();
        assert_eq!(dock.state(), DockState::SafetyCard);
        dock.on_escape();
        assert_eq!(dock.state(), DockState::IdleDot);
        assert!(!dock.needs_tick());

        // Settings via module or direct call opens SettingsWindow
        dock.on_open_flyout(DockModule::Settings);
        assert_eq!(dock.state(), DockState::SettingsWindow);
        dock.on_escape();
        assert_eq!(dock.state(), DockState::IdleDot);
        dock.on_open_settings();
        assert_eq!(dock.state(), DockState::SettingsWindow);
        assert!(!dock.needs_tick());
    }
}
