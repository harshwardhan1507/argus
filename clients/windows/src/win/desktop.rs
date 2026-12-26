//! Local commands pin a real window and its process identity before consent.
//! Neither a window title nor a foreground change is authority to type or close.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use freefall_client_core::backend::Input;
use freefall_client_core::plan::PlannedEvent;
use freefall_client_core::privacy::{TargetBinding, is_password_manager};
use freefall_client_core::protocol::Mode;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTextPattern, TreeScope_Descendants,
    UIA_AutomationIdPropertyId, UIA_ControlTypePropertyId, UIA_DocumentControlTypeId, UIA_TabItemControlTypeId,
    UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::{input, probe};
use crate::jarvis::{ActionKind, FastAction};
use crate::{app, winlist};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub hwnd: isize,
    pub binding: TargetBinding,
    pub exe: String,
    class: String,
}

fn permitted(exe: &str, class: &str, title: &str) -> bool {
    !class.is_empty()
        && !winlist::is_shell_window(class)
        && !class.starts_with("Freefall")
        && !class.starts_with("Argus")
        && !matches!(
            class,
            "Windows.UI.Composition.DesktopWindowContentBridge" | "#32770" | "TaskListThumbnailWnd"
        )
        && !matches!(
            exe,
            "" | "argus-app"
                | "argus-windows"
                | "freefall-app"
                | "shellexperiencehost"
                | "startmenuexperiencehost"
                | "searchhost"
                | "applicationframehost"
                | "textinputhost"
        )
        && (exe != "explorer" || winlist::FOLDER_CLASSES.contains(&class))
        && !title.to_ascii_lowercase().contains("argus settings")
        && !title.contains("A.R.G.U.S. Settings")
}

impl Target {
    pub fn from_raw(w: &winlist::RawWindow) -> Option<Self> {
        if !w.visible || w.tool || w.cloaked || w.pid == std::process::id() || winlist::is_shell_window(&w.class) {
            return None;
        }
        let pid = winlist::owner(w).0;
        let image = probe::image_path(pid)?;
        let exe = app::app_name(&image).to_ascii_lowercase();
        let title = probe::title(w.hwnd);
        if pid == std::process::id() || !permitted(&exe, &w.class, &title) || is_password_manager(&image, &title) {
            return None;
        }
        let start_time = probe::start_time(pid)?;
        Some(Self {
            hwnd: w.hwnd,
            binding: TargetBinding { pid, start_time },
            exe,
            class: w.class.clone(),
        })
    }

    pub fn at(hwnd: isize) -> Option<Self> {
        (hwnd != 0)
            .then(|| probe::raw_window(probe::hwnd(hwnd)))
            .as_ref()
            .and_then(Self::from_raw)
    }

    pub fn front() -> Option<Self> {
        Self::at(unsafe { GetForegroundWindow() }.0 as isize)
    }

    fn h(&self) -> HWND {
        probe::hwnd(self.hwnd)
    }

    pub fn live(&self) -> bool {
        Self::at(self.hwnd).as_ref() == Some(self)
    }

    pub fn matches(&self, exes: &[&str]) -> bool {
        exes.is_empty() || exes.contains(&self.exe.as_str())
    }

    fn check(&self, cancel: &AtomicBool) -> Result<(), String> {
        if cancel.load(Ordering::Acquire) || !self.live() {
            return Err("The selected window is no longer available".into());
        }
        Ok(())
    }

    fn foreground(&self) -> bool {
        unsafe { GetForegroundWindow() == self.h() }
    }

    pub fn activate(&self, cancel: &AtomicBool) -> Result<(), String> {
        self.check(cancel)?;
        unsafe {
            if IsIconic(self.h()).as_bool() {
                let _ = ShowWindowAsync(self.h(), SW_RESTORE);
            }
            if !self.foreground() {
                let _ = SetForegroundWindow(self.h());
            }
        }
        if !self.foreground() {
            let uia = automation()?;
            unsafe {
                if let Ok(root) = uia.ElementFromHandle(self.h()) {
                    let _ = root.SetFocus();
                }
            }
        }
        wait_for(cancel, 700, || {
            self.foreground() && !unsafe { IsIconic(self.h()) }.as_bool()
        })
        .then_some(())
        .ok_or_else(|| "Windows did not give the selected app focus. Select it and try again.".into())
    }

    pub fn description(&self) -> String {
        let clean = |s: &str| {
            s.chars()
                .filter(|c| c.is_ascii_alphanumeric() || "-_.".contains(*c))
                .take(48)
                .collect::<String>()
        };
        format!(
            "{} (class {}, hwnd {}, pid {})",
            clean(&self.exe),
            clean(&self.class),
            self.hwnd,
            self.binding.pid
        )
    }
}

fn wait_for(cancel: &AtomicBool, ms: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    while !cancel.load(Ordering::Acquire) && Instant::now() < end {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    false
}

#[derive(Default)]
pub(super) struct Session {
    pub last_active_hwnd: Option<Target>,
    pub last_opened_app: Option<String>,
    previous: Option<Target>,
    minimized: Option<Target>,
}

impl Session {
    pub fn remember(&mut self, target: Target, opened: bool) {
        if opened {
            self.last_opened_app = Some(target.exe.clone());
        }
        if self.last_active_hwnd.as_ref() != Some(&target) {
            self.previous = self.last_active_hwnd.replace(target);
        }
    }

    pub fn after_action(&mut self, target: Target, kind: &ActionKind) {
        self.minimized = (*kind == ActionKind::MinimizeActive).then(|| target.clone());
        if target.live() {
            self.remember(
                target,
                matches!(
                    kind,
                    ActionKind::Launch | ActionKind::OpenUrl | ActionKind::SearchFiles { .. }
                ),
            );
        } else if self.last_active_hwnd.as_ref() == Some(&target) {
            self.last_active_hwnd = None;
        }
    }

    pub fn select(&self, action: &FastAction) -> Option<Target> {
        use ActionKind::*;
        let pinned = |t: &&Target| t.live() && t.matches(&action.verify_exes);
        if matches!(action.kind, MaximizeActive | RestoreActive)
            && let Some(minimized) = self.minimized.as_ref().filter(pinned)
        {
            return Some(minimized.clone());
        }
        let current = self.last_active_hwnd.as_ref().filter(pinned);
        if action.kind == SwitchWindow {
            let other = |t: &Target| Some(t) != current && t.live();
            return self.previous.clone().filter(other).or_else(|| {
                probe::raw_windows()
                    .iter()
                    .filter(|w| w.on_screen())
                    .filter_map(Target::from_raw)
                    .find(other)
            });
        }
        if current.is_some() || action.verify_exes.is_empty() || !matches!(action.kind, CloseActive | CloseTab) {
            return current.cloned();
        }
        // A named close may find an app in the background, but never by title.
        let windows = probe::raw_windows();
        let mut candidates = windows
            .iter()
            .filter_map(Target::from_raw)
            .filter(|t| t.matches(&action.verify_exes));
        let only = candidates.next()?;
        candidates.next().is_none().then_some(only)
    }
}

fn automation() -> Result<IUIAutomation, String> {
    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
        .map_err(|_| "Windows UI Automation is unavailable".into())
}

pub(super) fn search_files(t: &Target, query: &str, cancel: &AtomicBool) -> Result<(), String> {
    use windows::Win32::UI::Accessibility::{IUIAutomationValuePattern, UIA_EditControlTypeId, UIA_ValuePatternId};
    use windows::core::BSTR;

    if t.exe != "explorer" || query.trim().is_empty() || query.chars().any(char::is_control) {
        return Err("Choose a valid file search".into());
    }
    let uia = automation()?;
    let mut value = None;
    // Only Windows 11's FileExplorerSearchBox is eligible. The address
    // bar is also an Edit and can launch programs, so never fall back to it.
    let found = wait_for(cancel, 3000, || unsafe {
        value = (|| {
            let root = uia.ElementFromHandle(t.h()).ok()?;
            let search = uia
                .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from("FileExplorerSearchBox"))
                .ok()?;
            let group = root.FindFirst(TreeScope_Descendants, &search).ok()?;
            let is_edit = uia
                .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_EditControlTypeId.0))
                .ok()?;
            let edit = group.FindFirst(TreeScope_Descendants, &is_edit).ok()?;
            if edit.CurrentProcessId().ok()? as u32 != t.binding.pid || !edit.CurrentIsEnabled().ok()?.as_bool() {
                return None;
            }
            edit.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .ok()
        })();
        value.is_some()
    });
    let field = value
        .filter(|_| found)
        .ok_or("Windows Explorer search box is unavailable")?;
    t.check(cancel)?;
    unsafe { field.SetValue(&BSTR::from(query)) }.map_err(|_| "Could not set the Explorer search query")?;
    if wait_for(cancel, 3000, || t.live() && probe::title(t.hwnd).starts_with(query)) {
        Ok(())
    } else {
        Err("Explorer did not display results for the requested query".into())
    }
}

fn editor(uia: &IUIAutomation, t: &Target) -> Option<IUIAutomationElement> {
    if t.exe != "notepad" || !t.live() {
        return None;
    }
    unsafe {
        let root = uia.ElementFromHandle(t.h()).ok()?;
        let cond = uia
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_DocumentControlTypeId.0))
            .ok()?;
        let doc = root.FindFirst(TreeScope_Descendants, &cond).ok()?;
        let class = String::from_utf16_lossy(&doc.CurrentClassName().ok()?);
        if doc.CurrentProcessId().ok()? as u32 != t.binding.pid
            || !class.starts_with("RichEdit")
            || !doc.CurrentIsEnabled().ok()?.as_bool()
            || doc.CurrentIsOffscreen().ok()?.as_bool()
            || input::is_password_or_under(uia, &doc, t.binding.pid)
        {
            return None;
        }
        Some(doc)
    }
}

fn focus_editor(uia: &IUIAutomation, t: &Target, cancel: &AtomicBool) -> Result<IUIAutomationElement, String> {
    let doc = editor(uia, t).ok_or("No editable Notepad document. Check for a Save changes dialog.")?;
    t.check(cancel)?;
    unsafe {
        doc.SetFocus().map_err(|_| "Notepad could not focus its document")?;
        if !wait_for(cancel, 500, || {
            t.foreground() && doc.CurrentHasKeyboardFocus().is_ok_and(|v| v.as_bool())
        }) {
            return Err("Notepad did not keep keyboard focus".into());
        }
    }
    Ok(doc)
}

fn text_snapshot(doc: &IUIAutomationElement) -> Option<(String, Option<String>)> {
    let pattern = unsafe { doc.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }.ok()?;
    input::read_text_pattern(&pattern)
}

fn post(t: &Target, events: &[PlannedEvent], mode: Mode, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    t.check(cancel)?;
    if mode == Mode::Drive && !t.foreground() {
        return Err("Input stopped because focus moved to another window".into());
    }
    let mut driver = input::WinInput::default();
    driver.set_cancel_flag(cancel.clone());
    driver.pin_window(t.hwnd);
    let result = driver.post(events, mode, Some(t.binding));
    let _ = driver.release_all();
    result.map(|_| ())
}

fn write(t: &Target, text: &str, mode: Mode, cancel: &Arc<AtomicBool>) -> Result<String, String> {
    let uia = automation()?;
    let doc = if mode == Mode::Drive {
        t.activate(cancel)?;
        focus_editor(&uia, t, cancel)?
    } else {
        editor(&uia, t).ok_or("Select an editable Notepad document")?
    };
    let (before, selection) = text_snapshot(&doc).ok_or("Cannot verify this Notepad document safely")?;
    if selection.is_some_and(|s| !s.is_empty()) {
        return Err("Clear the text selection before writing to avoid replacing it".into());
    }
    let events = [PlannedEvent::Unicode { text: text.into() }];
    post(t, &events, mode, cancel)?;
    if wait_for(cancel, 1000, || {
        text_snapshot(&doc).is_some_and(|(after, _)| {
            after.len() == before.len() + text.len()
                && after
                    .match_indices(text)
                    .any(|(i, _)| before.get(..i) == after.get(..i) && before.get(i..) == after.get(i + text.len()..))
        })
    }) {
        Ok("Wrote text in Notepad".into())
    } else {
        Err("Could not verify the insertion. Check Notepad before retrying.".into())
    }
}

fn save_pending(uia: &IUIAutomation, t: &Target) -> bool {
    if t.exe != "notepad" {
        return false;
    }
    // Windows 11 uses an in-window WinUI ContentDialog, not a separate
    // #32770 window. Check control IDs rather than localized button labels.
    unsafe {
        let Ok(root) = uia.ElementFromHandle(t.h()) else {
            return false;
        };
        ["PrimaryButton", "SecondaryButton", "CloseButton"].iter().all(|id| {
            uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(*id))
                .and_then(|cond| root.FindFirst(TreeScope_Descendants, &cond))
                .and_then(|el| el.CurrentIsOffscreen())
                .is_ok_and(|offscreen| !offscreen.as_bool())
        })
    }
}

fn tab_count(uia: &IUIAutomation, t: &Target) -> Option<i32> {
    unsafe {
        let root = uia.ElementFromHandle(t.h()).ok()?;
        let cond = uia
            .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(UIA_TabItemControlTypeId.0))
            .ok()?;
        root.FindAll(TreeScope_Descendants, &cond).ok()?.Length().ok()
    }
}

fn tab(t: &Target, open: bool, mode: Mode, cancel: &Arc<AtomicBool>) -> Result<String, String> {
    use PlannedEvent::{KeyDown, KeyUp};
    if !matches!(
        t.exe.as_str(),
        "notepad" | "chrome" | "msedge" | "firefox" | "brave" | "explorer" | "windowsterminal"
    ) {
        return Err("Choose Notepad, a browser, File Explorer or Windows Terminal".into());
    }
    if mode != Mode::Drive {
        return Err("Tab shortcuts require Drive mode. Background keeps your keyboard on the current app.".into());
    }
    t.activate(cancel)?;
    let uia = automation()?;
    let before = tab_count(&uia, t)
        .filter(|n| *n > 0)
        .ok_or("Cannot verify the selected app's tabs")?;
    if t.exe == "notepad" {
        focus_editor(&uia, t, cancel)?;
    }
    let key = if !open {
        "w"
    } else if t.exe == "notepad" {
        "n"
    } else {
        "t"
    };
    let mut keys = vec!["ctrl"];
    if t.exe == "windowsterminal" {
        keys.push("shift");
    }
    keys.push(key);
    let events = keys
        .iter()
        .map(|s| KeyDown { key: (*s).into() })
        .chain(keys.iter().rev().map(|s| KeyUp { key: (*s).into() }))
        .collect::<Vec<_>>();
    post(t, &events, mode, cancel)?;
    let mut prompted = false;
    if !wait_for(cancel, 1800, || {
        prompted = !open && save_pending(&uia, t);
        prompted
            || (!open && !t.live())
            || tab_count(&uia, t).is_some_and(|n| if open { n > before } else { n < before })
    }) {
        return Err(if open {
            "No new tab was detected"
        } else {
            "Tab still open. Resolve any Save changes prompt."
        }
        .into());
    }
    if prompted {
        let _ = t.activate(cancel);
        return Ok("Notepad is waiting for you to save changes before closing the tab".into());
    }
    if t.exe == "notepad" && t.live() {
        focus_editor(&uia, t, cancel)?;
    }
    Ok(if open { "Opened a new tab" } else { "Closed tab" }.into())
}

pub(super) fn perform(t: &Target, action: &FastAction, mode: Mode, cancel: &Arc<AtomicBool>) -> Result<String, String> {
    use ActionKind::*;
    t.check(cancel)?;
    if !t.matches(&action.verify_exes) {
        return Err("Window does not match the requested application".into());
    }
    let h = t.h();
    match action.kind {
        Write => write(t, &action.target, mode, cancel),
        NewTab | CloseTab => tab(t, action.kind == NewTab, mode, cancel),
        SwitchWindow => {
            t.activate(cancel)?;
            Ok("Switched windows".into())
        }
        CloseActive => {
            unsafe { PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)) }
                .map_err(|_| "Windows refused the close request")?;
            let uia = (t.exe == "notepad").then(automation).transpose()?;
            let mut prompted = false;
            let responded = wait_for(cancel, 1800, || {
                prompted = uia.as_ref().is_some_and(|uia| save_pending(uia, t));
                prompted || !t.live()
            });
            if prompted {
                // Bring Notepad forward so the user can see and resolve its Save changes dialog.
                let _ = t.activate(cancel);
                Ok("Notepad is waiting for you to save changes before closing the window".into())
            } else if responded {
                Ok(format!("Closed {}", t.exe))
            } else {
                Err(format!("{} is still open. Check for a Save changes dialog.", t.exe))
            }
        }
        MinimizeActive | MaximizeActive | RestoreActive => {
            let (how, label) = match action.kind {
                MinimizeActive => (SW_MINIMIZE, "Minimized window"),
                MaximizeActive => (SW_MAXIMIZE, "Maximized window"),
                _ => (SW_RESTORE, "Restored window"),
            };
            unsafe {
                let _ = ShowWindowAsync(h, how);
            }
            if wait_for(cancel, 1200, || unsafe {
                t.live()
                    && match action.kind {
                        MinimizeActive => IsIconic(h).as_bool(),
                        MaximizeActive => IsZoomed(h).as_bool() && !IsIconic(h).as_bool(),
                        _ => !IsZoomed(h).as_bool() && !IsIconic(h).as_bool(),
                    }
            }) {
                Ok(label.into())
            } else {
                Err("The selected window did not change state".into())
            }
        }
        _ => Err("Unsupported window action".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excludes_own_ui_shell_and_settings() {
        for class in winlist::SHELL_CLASSES {
            assert!(!permitted("explorer", class, ""));
        }
        assert!(!permitted("argus-app", "Notepad", "test"));
        assert!(!permitted("msedge", "Chrome_WidgetWin_1", "ARGUS Settings"));
        assert!(!permitted("explorer", "FreefallDock", ""));
        assert!(permitted("explorer", "CabinetWClass", "Home"));
        assert!(permitted("notepad", "Notepad", "Untitled"));
    }
}
