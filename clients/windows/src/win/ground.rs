//! Real desktop grounding & closed-loop post-action verification.
//!
//! Uses DPI-aware Win32 DWM frame bounds (`probe::raw_windows`) and Windows UI
//! Automation (`Shell_TrayWnd` taskbar buttons) instead of hardcoded screen
//! coordinates. Confirms that a launched app actually produced a visible window
//! and detects modal/profile-picker dialogs (e.g. "Who's using Chrome?").

use std::time::{Duration, Instant};

use windows::Win32::System::Com::CLSCTX_INPROC_SERVER;
use windows::Win32::System::Com::CoCreateInstance;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
use windows::core::w;

use super::desktop::Target;
use super::probe;
use crate::jarvis::ActionKind;

#[derive(Debug, Clone)]
pub struct GroundedTarget {
    pub hwnd: isize,
    /// `[left, top, right, bottom]` in DPI-aware physical screen pixels.
    pub bounds: [i32; 4],
    pub title: String,
    pub is_profile_picker: bool,
    pub source: &'static str,
}

fn is_valid_bounds(b: [i32; 4]) -> bool {
    (b[2] - b[0]) >= 40 && (b[3] - b[1]) >= 40
}

fn looks_like_profile_picker(title: &str) -> bool {
    let l = title.to_lowercase();
    l.contains("who's using chrome") || l.contains("select a profile") || l.contains("choose a profile")
}

/// Snapshot all currently visible top-level window handles matching `(exes, titles)`.
pub fn matching_windows(exes: &[&str], titles: &[&str]) -> Vec<GroundedTarget> {
    let mut found = Vec::new();
    for raw in probe::raw_windows() {
        if !raw.visible || raw.cloaked || raw.iconic || raw.tool || !is_valid_bounds(raw.bounds) {
            continue;
        }
        let Some(t) = Target::from_raw(&raw) else { continue };
        let title = probe::title(raw.hwnd);
        let title_lower = title.to_lowercase();
        if (!exes.is_empty() && t.matches(exes)) || (exes.is_empty() && titles.iter().any(|k| title_lower.contains(k)))
        {
            let is_profile_picker = looks_like_profile_picker(&title);
            found.push(GroundedTarget {
                hwnd: raw.hwnd,
                bounds: raw.bounds,
                title,
                is_profile_picker,
                source: "win32_dwm",
            });
        }
    }
    found
}

/// Locate a real taskbar button via Windows UI Automation (no hardcoded coords).
pub fn locate_taskbar_button(keywords: &[&str]) -> Option<GroundedTarget> {
    if keywords.is_empty() {
        return None;
    }
    unsafe {
        let tray = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let root = uia.ElementFromHandle(tray).ok()?;
        let cond = uia
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_ButtonControlTypeId.0))
            .ok()?;
        let buttons = root.FindAll(TreeScope_Descendants, &cond).ok()?;
        let count = buttons.Length().ok()?;
        for i in 0..count.min(80) {
            let Ok(el) = buttons.GetElement(i) else { continue };
            let name = el
                .CurrentName()
                .map(|s| String::from_utf16_lossy(&s))
                .unwrap_or_default();
            let low = name.to_lowercase();
            if keywords.iter().any(|k| low.contains(k)) {
                let r = el.CurrentBoundingRectangle().ok()?;
                let bounds = [r.left, r.top, r.right, r.bottom];
                if (bounds[2] - bounds[0]) >= 16 && (bounds[3] - bounds[1]) >= 16 {
                    return Some(GroundedTarget {
                        hwnd: tray.0 as isize,
                        bounds,
                        title: name,
                        is_profile_picker: false,
                        source: "uia_taskbar",
                    });
                }
            }
        }
    }
    None
}

/// Closed-loop verifier: polls up to `timeout` after launching an app/URL to
/// confirm a visible window actually appeared, returning its real physical bounds.
pub fn verify_window(
    before_hwnds: &[isize],
    exes: &[&str],
    titles: &[&str],
    timeout: Duration,
    cancelled: impl Fn() -> bool,
) -> Option<GroundedTarget> {
    let started = Instant::now();
    let deadline = started + timeout;
    while Instant::now() < deadline && !cancelled() {
        let now = matching_windows(exes, titles);
        // Prefer a brand-new window that didn't exist before launch.
        if let Some(fresh) = now.iter().find(|w| !before_hwnds.contains(&w.hwnd)) {
            return Some(fresh.clone());
        }
        // Existing windows must come to the front. Do not announce success
        // just because an unrelated matching window was already visible.
        let front = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() }.0 as isize;
        // Notepad can leave its old window in front for several hundred ms
        // while starting another top-level window. Don't reuse that editor.
        if (!exes.contains(&"notepad") || started.elapsed() >= Duration::from_millis(1500))
            && let Some(active) = now.iter().find(|w| w.hwnd == front)
        {
            return Some(active.clone());
        }
        std::thread::sleep(Duration::from_millis(35));
    }
    None
}

pub(super) fn perform_audio_action(kind: &ActionKind) -> Result<String, String> {
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};

    let error = |err| format!("Windows audio control failed ({err})");
    unsafe {
        match kind {
            ActionKind::SetVolume(_) | ActionKind::AdjustVolume(_) | ActionKind::Mute(_) => {
                let devices: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER).map_err(error)?;
                let device = devices.GetDefaultAudioEndpoint(eRender, eConsole).map_err(error)?;
                let audio: IAudioEndpointVolume = device.Activate(CLSCTX_INPROC_SERVER, None).map_err(error)?;
                if matches!(kind, ActionKind::SetVolume(_) | ActionKind::AdjustVolume(_)) {
                    let desired = match *kind {
                        ActionKind::SetVolume(percent) => f32::from(percent) / 100.0,
                        ActionKind::AdjustVolume(delta) => (audio.GetMasterVolumeLevelScalar().map_err(error)?
                            + f32::from(delta) / 100.0)
                            .clamp(0.0, 1.0),
                        _ => unreachable!(),
                    };
                    audio
                        .SetMasterVolumeLevelScalar(desired, std::ptr::null())
                        .map_err(error)?;
                    let actual = (audio.GetMasterVolumeLevelScalar().map_err(error)? * 100.0).round();
                    Ok(format!("Volume is {actual}%"))
                } else if let ActionKind::Mute(mute) = kind {
                    audio.SetMute(*mute, std::ptr::null()).map_err(error)?;
                    Ok(if audio.GetMute().map_err(error)?.as_bool() {
                        "Audio muted"
                    } else {
                        "Audio unmuted"
                    }
                    .into())
                } else {
                    unreachable!()
                }
            }
            ActionKind::Media(command) => {
                use crate::jarvis::MediaCommand::*;
                use windows::Media::Control::{
                    GlobalSystemMediaTransportControlsSessionManager as Manager,
                    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback,
                };
                let manager = Manager::RequestAsync().and_then(|op| op.join()).map_err(error)?;
                let session = manager
                    .GetCurrentSession()
                    .map_err(|_| "No active Windows media session")?;
                let state = session
                    .GetPlaybackInfo()
                    .and_then(|info| info.PlaybackStatus())
                    .map_err(error)?;
                let op = match command {
                    Play if state == Playback::Playing => return Ok("Media already playing".into()),
                    Pause if state == Playback::Paused => return Ok("Media already paused".into()),
                    Play => session.TryPlayAsync(),
                    Pause => session.TryPauseAsync(),
                    PlayPause => session.TryTogglePlayPauseAsync(),
                    Next => session.TrySkipNextAsync(),
                    Previous => session.TrySkipPreviousAsync(),
                };
                if !op.and_then(|op| op.join()).map_err(error)? {
                    return Err("The media player declined this command".into());
                }
                Ok("Media command accepted".into())
            }
            _ => Err("Unknown audio action".into()),
        }
    }
}

pub(super) fn screenshot(cancelled: impl Fn() -> bool) -> Result<String, String> {
    use freefall_client_core::{backend::Capture, privacy};
    use std::io::Write;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

    let pointer = super::voice::pointer();
    let mut capture = super::capture::WinCapture::new(None)?;
    let displays = capture.displays();
    let display = displays
        .iter()
        .find(|display| {
            pointer.is_some_and(|[x, y]| {
                let [left, top] = display.origin;
                x >= left && x < left + display.width_pt && y >= top && y < top + display.height_pt
            })
        })
        .or(displays.first())
        .ok_or("Windows has no display to capture")?;
    let region = capture
        .display_bounds(display.id)
        .ok_or("The selected display is unavailable")?;
    // Match the session path: mask password managers visible before or after the grab.
    let hide = privacy::hidden_rects(&capture.password_manager_windows(), region);
    let frame = capture.grab(
        display.id,
        &privacy::CapturePlan {
            region,
            keep: None,
            windows: None,
            hide,
            hide_password_managers: true,
        },
    )?;
    if cancelled() {
        return Err("Screenshot cancelled".into());
    }
    let pictures = unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None)
            .map_err(|error| format!("Could not locate Pictures ({error})"))?;
        let result = path.to_string();
        CoTaskMemFree(Some(path.0.cast()));
        result.map_err(|error| format!("Could not read the Pictures path ({error})"))?
    };
    let folder = std::path::PathBuf::from(pictures).join("Freefall");
    std::fs::create_dir_all(&folder).map_err(|error| format!("Could not create screenshot folder ({error})"))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros();
    let path = folder.join(format!("Screenshot-{stamp}.jpg"));
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .map_err(|error| format!("Could not create screenshot ({error})"))?;
    if let Err(error) = file.write_all(&frame.jpeg) {
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(format!("Could not write screenshot ({error})"));
    }
    Ok(format!("Saved screenshot to {}", path.display()))
}
