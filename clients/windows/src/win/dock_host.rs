//! Win32 overlay/dock host helpers for the floating A.R.G.U.S. dock.
//!
//! Uses only the already-pinned `windows = "=0.101.0"` crate (no extra
//! dependencies). The OS-neutral state machine and rect math live in
//! [`crate::dock`]; this module applies those rects and window styles to a
//! Win32 `HWND` and serializes event-driven payloads for WebView2's
//! `PostWebMessageAsJson`.

use serde_json::json;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongW, HWND_TOPMOST, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetWindowDisplayAffinity, SetWindowLongW, SetWindowPos, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WINDOW_EX_STYLE,
    WINDOW_STYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::dock::Rect;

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
        assert_eq!(
            transcript,
            json!({
                "type": "transcript",
                "text": "Open Gmail",
                "tier": "fast",
                "done": false,
            })
        );

        let transcript_none: serde_json::Value = serde_json::from_str(
            &DockEvent::Transcript {
                text: "Done".into(),
                tier: None,
                done: true,
            }
            .to_json(),
        )
        .unwrap();
        assert_eq!(transcript_none["tier"], serde_json::Value::Null);
        assert_eq!(transcript_none["done"], true);

        let safety: serde_json::Value = serde_json::from_str(
            &DockEvent::SafetyPrompt {
                id: "req-42".into(),
                summary: "Delete temp files".into(),
            }
            .to_json(),
        )
        .unwrap();
        assert_eq!(
            safety,
            json!({
                "type": "safety_prompt",
                "id": "req-42",
                "summary": "Delete temp files",
            })
        );

        let setting: serde_json::Value = serde_json::from_str(
            &DockEvent::SettingUpdated {
                key: "theme".into(),
                value: json!("clear"),
            }
            .to_json(),
        )
        .unwrap();
        assert_eq!(
            setting,
            json!({
                "type": "setting_updated",
                "key": "theme",
                "value": "clear",
            })
        );
    }
}
