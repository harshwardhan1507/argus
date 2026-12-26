//! Local commands pin a real window and its process identity before consent.
//! Neither a window title nor a foreground change is authority to type or close.
use std::collections::HashMap;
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
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern, IUIAutomationTextPattern,
    TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_ControlTypePropertyId, UIA_DocumentControlTypeId,
    UIA_InvokePatternId, UIA_TabItemControlTypeId, UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::{input, probe};
use crate::jarvis::{ActionKind, EditCommand, FastAction};
use crate::{app, winlist};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub hwnd: isize,
    pub binding: TargetBinding,
    pub exe: String,
    class: String,
}

pub(crate) fn permitted(exe: &str, class: &str, title: &str) -> bool {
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

/// Map an OS-verified UWP `AppUserModelID` onto its logical executable name when
/// Windows suspended/detached the frame host's `CoreWindow` child. Never matches by title alone.
fn aumid_exe(aumid: &str) -> Option<&'static str> {
    let low = aumid.to_ascii_lowercase();
    if low.starts_with("microsoft.windowscalculator_") {
        Some("calculatorapp")
    } else if low.starts_with("microsoft.windowsnotepad_") {
        Some("notepad")
    } else if low.starts_with("windows.immersivecontrolpanel_") || low.starts_with("microsoft.windows.settings") {
        Some("systemsettings")
    } else {
        None
    }
}

impl Target {
    pub fn from_raw(w: &winlist::RawWindow) -> Option<Self> {
        if !w.visible || w.tool || w.cloaked || w.pid == std::process::id() || winlist::is_shell_window(&w.class) {
            return None;
        }
        let mut pid = winlist::owner(w).0;
        let mut image = probe::image_path(pid)?;
        let mut exe = app::app_name(&image).to_ascii_lowercase();
        if w.class == winlist::FRAME_HOST_CLASS && w.frame_host && exe == "applicationframehost" {
            let mapped = probe::window_aumid(probe::hwnd(w.hwnd)).and_then(|id| aumid_exe(&id).map(str::to_string))?;
            exe = mapped;
            pid = w.pid;
            image = probe::image_path(pid)?;
        }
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

    pub(super) fn h(&self) -> HWND {
        probe::hwnd(self.hwnd)
    }

    pub fn live(&self) -> bool {
        Self::at(self.hwnd).as_ref() == Some(self)
    }

    pub fn matches(&self, exes: &[&str]) -> bool {
        exes.is_empty() || exes.contains(&self.exe.as_str())
    }

    pub(super) fn check(&self, cancel: &AtomicBool) -> Result<(), String> {
        if cancel.load(Ordering::Acquire) || !self.live() {
            return Err("The selected window is no longer available".into());
        }
        Ok(())
    }

    pub(super) fn foreground(&self) -> bool {
        unsafe { GetForegroundWindow() == self.h() }
    }

    pub fn activate(&self, cancel: &AtomicBool) -> Result<(), String> {
        self.check(cancel)?;
        for attempt in 0..3 {
            unsafe {
                if IsIconic(self.h()).as_bool() {
                    let _ = ShowWindowAsync(self.h(), SW_RESTORE);
                }
                if !self.foreground() {
                    let _ = SetForegroundWindow(self.h());
                }
            }
            if !self.foreground()
                && let Ok(uia) = automation()
            {
                unsafe {
                    if let Ok(root) = uia.ElementFromHandle(self.h()) {
                        let _ = root.SetFocus();
                    }
                }
            }
            let wait_ms = if attempt == 0 { 450 } else { 300 };
            if wait_for(cancel, wait_ms, || {
                self.foreground() && !unsafe { IsIconic(self.h()) }.as_bool()
            }) {
                return Ok(());
            }
            self.check(cancel)?;
        }
        Err("Windows did not give the selected app focus. Select it and try again.".into())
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
    pub last_by_exe: HashMap<String, Target>,
    pub last_scroll: Option<(Instant, isize, bool)>,
    previous: Option<Target>,
    minimized: Option<Target>,
}

impl Session {
    pub fn remember(&mut self, target: Target, opened: bool) {
        if opened {
            self.last_opened_app = Some(target.exe.clone());
        }
        self.last_by_exe.insert(target.exe.clone(), target.clone());
        if self.last_active_hwnd.as_ref() != Some(&target) {
            self.previous = self.last_active_hwnd.replace(target);
        }
    }

    pub fn after_action(&mut self, target: Target, kind: &ActionKind) {
        self.minimized = (*kind == ActionKind::MinimizeActive).then(|| target.clone());
        match kind {
            ActionKind::ScrollDown => self.last_scroll = Some((Instant::now(), target.hwnd, true)),
            ActionKind::ScrollUp => self.last_scroll = Some((Instant::now(), target.hwnd, false)),
            _ => {}
        }
        if target.live() {
            self.remember(
                target,
                matches!(
                    kind,
                    ActionKind::Launch | ActionKind::OpenUrl | ActionKind::SearchFiles { .. }
                ),
            );
        } else {
            self.last_by_exe.retain(|_, v| v != &target);
            if self.last_active_hwnd.as_ref() == Some(&target) {
                self.last_active_hwnd = None;
            }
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
            if !action.verify_exes.is_empty() {
                return current
                    .cloned()
                    .or_else(|| Target::front().filter(|t| t.matches(&action.verify_exes)))
                    .or_else(|| {
                        action
                            .verify_exes
                            .iter()
                            .find_map(|exe| self.last_by_exe.get(*exe).filter(pinned).cloned())
                    })
                    .or_else(|| self.previous.as_ref().filter(pinned).cloned())
                    .or_else(|| {
                        let windows = probe::raw_windows();
                        let mut candidates = windows
                            .iter()
                            .filter_map(Target::from_raw)
                            .filter(|t| t.matches(&action.verify_exes));
                        let only = candidates.next()?;
                        candidates.next().is_none().then_some(only)
                    });
            }
            let other = |t: &Target| Some(t) != current && t.live();
            return self.previous.clone().filter(other).or_else(|| {
                probe::raw_windows()
                    .iter()
                    .filter(|w| w.on_screen())
                    .filter_map(Target::from_raw)
                    .find(other)
            });
        }
        if current.is_some() {
            return current.cloned();
        }
        if matches!(action.kind, Media(_)) {
            if let Some(front) = Target::front().filter(|t| is_browser_exe(&t.exe)) {
                return Some(front);
            }
            if let Some(last) = self.last_active_hwnd.as_ref().filter(|t| t.live() && is_browser_exe(&t.exe)) {
                return Some(last.clone());
            }
        }
        if matches!(action.kind, Write | CalculatorInput | UiControl(_)) {
            if let Some(front) = Target::front().filter(|t| t.matches(&action.verify_exes)) {
                return Some(front);
            }
            if let Some(remembered) = action
                .verify_exes
                .iter()
                .find_map(|exe| self.last_by_exe.get(*exe).filter(pinned).cloned())
            {
                return Some(remembered);
            }
            if let Some(prev) = self.previous.as_ref().filter(pinned) {
                return Some(prev.clone());
            }
        }
        // For unambiguous single-window browser/tab commands, allow fallback
        // to the sole matching window even if focus briefly left the app.
        let wants_browser = matches!(
            action.kind,
            NextTab | PrevTab | RestoreTab | BrowserBack | BrowserForward | BrowserRefresh
        );
        if wants_browser && action.verify_exes.is_empty() {
            let windows = probe::raw_windows();
            let mut candidates = windows
                .iter()
                .filter_map(Target::from_raw)
                .filter(|t| is_browser_exe(&t.exe) || (matches!(action.kind, NextTab | PrevTab) && t.exe == "notepad"));
            let only = candidates.next()?;
            return candidates.next().is_none().then_some(only);
        }
        if action.verify_exes.is_empty() || !matches!(action.kind, CloseActive | CloseTab | Write | CalculatorInput) {
            return None;
        }
        // A named close, Calculator UI expression, or Notepad dictation may find an
        // unambiguous sole window in the background, but never by window title.
        let windows = probe::raw_windows();
        let mut candidates = windows
            .iter()
            .filter_map(Target::from_raw)
            .filter(|t| t.matches(&action.verify_exes));
        let only = candidates.next()?;
        candidates.next().is_none().then_some(only)
    }
}

pub(super) fn automation() -> Result<IUIAutomation, String> {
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
        let all = root.FindAll(TreeScope_Descendants, &cond).ok()?;
        let count = all.Length().ok()?;
        let mut fallback = None;
        for i in 0..count {
            let Ok(doc) = all.GetElement(i) else { continue };
            let Ok(cls) = doc.CurrentClassName() else { continue };
            let class = String::from_utf16_lossy(&cls);
            if doc.CurrentProcessId().ok()? as u32 != t.binding.pid
                || !class.starts_with("RichEdit")
                || !doc.CurrentIsEnabled().unwrap_or(false.into()).as_bool()
                || doc.CurrentIsOffscreen().unwrap_or(true.into()).as_bool()
                || input::is_password_or_under(uia, &doc, t.binding.pid)
            {
                continue;
            }
            if doc.CurrentHasKeyboardFocus().unwrap_or(false.into()).as_bool() {
                return Some(doc);
            }
            fallback = Some(doc);
        }
        fallback
    }
}

fn focus_editor(uia: &IUIAutomation, t: &Target, cancel: &Arc<AtomicBool>) -> Result<IUIAutomationElement, String> {
    let mut last_err = "No editable Notepad document. Check for a Save changes dialog.";
    for _ in 0..3 {
        t.check(cancel)?;
        let Some(doc) = editor(uia, t) else {
            last_err = "No editable Notepad document. Check for a Save changes dialog.";
            std::thread::sleep(Duration::from_millis(80));
            continue;
        };
        unsafe {
            if doc.SetFocus().is_ok()
                && wait_for(cancel, 450, || {
                    t.foreground() && doc.CurrentHasKeyboardFocus().is_ok_and(|v| v.as_bool())
                })
            {
                // Win11 Store Notepad creates its RichEditD2DPT editor asynchronously on
                // launch/tab open; drain its UI message queue before SendInput types.
                let mut res = 0usize;
                let _ = SendMessageTimeoutW(
                    t.h(),
                    WM_NULL,
                    WPARAM(0),
                    LPARAM(0),
                    SMTO_ABORTIFHUNG | SMTO_BLOCK,
                    300,
                    Some(&mut res),
                );
                std::thread::sleep(Duration::from_millis(80));
                if t.foreground() {
                    if let Ok(doc_hwnd) = doc.CurrentNativeWindowHandle()
                        && !doc_hwnd.0.is_null()
                    {
                        let tid = GetWindowThreadProcessId(t.h(), None);
                        let mut gui = GUITHREADINFO {
                            cbSize: size_of::<GUITHREADINFO>() as u32,
                            ..Default::default()
                        };
                        let win32_focused = GetGUIThreadInfo(tid, &mut gui).is_ok() && gui.hwndFocus == doc_hwnd;
                        if !win32_focused && let Ok(r) = doc.CurrentBoundingRectangle() {
                            let x = (r.left + r.right) as f64 / 2.0;
                            let y = (r.top + r.bottom) as f64 / 2.0;
                            let click = [
                                PlannedEvent::MouseMove { x, y },
                                PlannedEvent::MouseDown {
                                    button: freefall_client_core::lines::Button::Left,
                                },
                                PlannedEvent::MouseUp {
                                    button: freefall_client_core::lines::Button::Left,
                                },
                            ];
                            let _ = post(t, &click, Mode::Drive, cancel);
                            let _ = wait_for(cancel, 250, || {
                                GetGUIThreadInfo(tid, &mut gui).is_ok() && gui.hwndFocus == doc_hwnd
                            });
                        }
                    }
                    return Ok(doc);
                }
            }
        }
        last_err = "Notepad did not keep keyboard focus";
        std::thread::sleep(Duration::from_millis(60));
    }
    Err(last_err.into())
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

/// Strict, Unicode-safe readback matcher: verifies that `after` equals `before`
/// with `expected` actually inserted (or replacing `selection`), after newline
/// normalization. Arbitrary unrelated text changes return `false`.
pub(super) fn insertion_matches(before: &str, after: &str, expected: &str, selection: Option<&str>) -> bool {
    let b = crate::background::normalize_newlines(before);
    let a = crate::background::normalize_newlines(after);
    let e = crate::background::normalize_newlines(expected);
    if e.is_empty() {
        return a == b;
    }
    if let Some(sel) = selection.filter(|s| !s.is_empty()) {
        let s = crate::background::normalize_newlines(sel);
        if a.len() + s.len() != b.len() + e.len() {
            return false;
        }
        return b.match_indices(&s).any(|(i, _)| {
            a.get(..i) == b.get(..i)
                && a.get(i..i + e.len()) == Some(e.as_str())
                && a.get(i + e.len()..) == b.get(i + s.len()..)
        });
    }
    if a.len() == b.len() + e.len()
        && a.match_indices(&e)
            .any(|(i, _)| b.get(..i) == a.get(..i) && b.get(i..) == a.get(i + e.len()..))
    {
        return true;
    }
    // Win11 RichEditD2DPT emits a trailing implicit `\r` (`\n` after normalization)
    // once the first text enters a previously empty document.
    if !b.ends_with('\n') && !e.ends_with('\n') && let Some(a_trimmed) = a.strip_suffix('\n') {
        return a_trimmed.len() == b.len() + e.len()
            && a_trimmed
                .match_indices(&e)
                .any(|(i, _)| b.get(..i) == a_trimmed.get(..i) && b.get(i..) == a_trimmed.get(i + e.len()..));
    }
    false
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
    if selection.as_ref().is_some_and(|s| !s.is_empty()) {
        return Err("Clear the text selection before writing to avoid replacing it".into());
    }
    let events = [PlannedEvent::Unicode { text: text.into() }];
    post(t, &events, mode, cancel)?;
    let doc_hwnd = unsafe { doc.CurrentNativeWindowHandle() }
        .ok()
        .filter(|h| !h.0.is_null())
        .unwrap_or_else(|| t.h());
    let poll_match = || {
        if cancel.load(Ordering::Acquire) || !t.live() {
            return false;
        }
        let pid_ok = unsafe { doc.CurrentProcessId() }.ok() == Some(t.binding.pid as i32);
        pid_ok
            && text_snapshot(&doc)
                .is_some_and(|(after, _)| insertion_matches(&before, &after, text, selection.as_deref()))
    };
    if wait_for(cancel, crate::background::READBACK_WAIT_MS, poll_match) {
        return Ok("Wrote text in Notepad".into());
    }
    // Wait for the control's UI thread to pump pending messages before failing.
    let answered = !cancel.load(Ordering::Acquire)
        && unsafe {
            SendMessageTimeoutW(
                doc_hwnd,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                crate::background::SETTLE_TIMEOUT_MS,
                None,
            )
        }
        .0 != 0;
    if answered && wait_for(cancel, crate::background::READBACK_SETTLE_MS, poll_match) {
        return Ok("Wrote text in Notepad".into());
    }
    Err("Could not verify the insertion. Check Notepad before retrying.".into())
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

fn tab(t: &Target, open: bool, _mode: Mode, cancel: &Arc<AtomicBool>) -> Result<String, String> {
    use PlannedEvent::{KeyDown, KeyUp};
    if !matches!(
        t.exe.as_str(),
        "notepad" | "chrome" | "msedge" | "firefox" | "brave" | "explorer" | "windowsterminal"
    ) {
        return Err("Choose Notepad, a browser, File Explorer or Windows Terminal".into());
    }
    // `perform()` is only invoked for explicit user-requested local commands.
    // Activate the pinned target and send the shortcut via Drive input with
    // full modifier-guard / window-pin / cancel protection.
    let mode = Mode::Drive;
    t.activate(cancel)?;
    let uia = automation()?;
    let before = tab_count(&uia, t)
        .filter(|n| *n > 0)
        .ok_or("Cannot verify the selected app's tabs")?;
    let before_title = is_browser_exe(&t.exe).then(|| probe::title(t.hwnd));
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
            || before_title.as_ref().is_some_and(|prev| {
                let now = probe::title(t.hwnd);
                !now.is_empty() && &now != prev
            })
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

fn send_chord(t: &Target, keys: &[&str], mode: Mode, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    use PlannedEvent::{KeyDown, KeyUp};
    let events = keys
        .iter()
        .map(|s| KeyDown { key: (*s).into() })
        .chain(keys.iter().rev().map(|s| KeyUp { key: (*s).into() }))
        .collect::<Vec<_>>();
    post(t, &events, mode, cancel)
}

fn is_browser_exe(exe: &str) -> bool {
    matches!(exe, "chrome" | "msedge" | "firefox" | "brave")
}

fn browser_action(t: &Target, kind: &ActionKind, _mode: Mode, cancel: &Arc<AtomicBool>) -> Result<String, String> {
    use ActionKind::*;
    let allowed = match kind {
        NextTab | PrevTab => {
            is_browser_exe(&t.exe) || matches!(t.exe.as_str(), "notepad" | "explorer" | "windowsterminal")
        }
        RestoreTab => is_browser_exe(&t.exe),
        BrowserBack | BrowserForward | BrowserRefresh => is_browser_exe(&t.exe) || t.exe == "explorer",
        ScrollUp | ScrollDown => true,
        _ => false,
    };
    if !allowed {
        return Err("Select a supported browser window for this action".into());
    }
    let mode = Mode::Drive;
    t.activate(cancel)?;
    let (keys, label): (&[&str], &str) = match kind {
        NextTab => (&["ctrl", "tab"], "Switched to next tab"),
        PrevTab => (&["ctrl", "shift", "tab"], "Switched to previous tab"),
        RestoreTab => (&["ctrl", "shift", "t"], "Restored closed tab"),
        BrowserBack => (&["alt", "left"], "Went back"),
        BrowserForward => (&["alt", "right"], "Went forward"),
        BrowserRefresh => (&["f5"], "Refreshed page"),
        ScrollDown => (&["pagedown"], "Scrolled down"),
        ScrollUp => (&["pageup"], "Scrolled up"),
        _ => unreachable!(),
    };
    send_chord(t, keys, mode, cancel)?;
    Ok(label.into())
}

fn edit_shortcut(t: &Target, cmd: EditCommand, _mode: Mode, cancel: &Arc<AtomicBool>) -> Result<String, String> {
    let mode = Mode::Drive;
    t.activate(cancel)?;
    if t.exe == "notepad" {
        let uia = automation()?;
        let _ = focus_editor(&uia, t, cancel)?;
    } else if cmd == EditCommand::NewLine {
        // Never blindly press Enter outside a verified non-password Notepad editor;
        // Enter can submit chat messages, payments, or login forms.
        return Err("New line shortcut is restricted to verified Notepad documents".into());
    }
    let (keys, label): (&[&str], &str) = match cmd {
        EditCommand::SelectAll => (&["ctrl", "a"], "Selected all"),
        EditCommand::Copy => (&["ctrl", "c"], "Copied selection"),
        EditCommand::Paste => (&["ctrl", "v"], "Pasted"),
        EditCommand::Cut => (&["ctrl", "x"], "Cut selection"),
        EditCommand::Undo => (&["ctrl", "z"], "Undid last change"),
        EditCommand::Redo => (&["ctrl", "y"], "Redid change"),
        EditCommand::NewLine => (&["return"], "Inserted new line"),
    };
    send_chord(t, keys, mode, cancel)?;
    Ok(label.into())
}

fn calc_button_aid(ch: char) -> Option<&'static str> {
    match ch {
        '0' => Some("num0Button"),
        '1' => Some("num1Button"),
        '2' => Some("num2Button"),
        '3' => Some("num3Button"),
        '4' => Some("num4Button"),
        '5' => Some("num5Button"),
        '6' => Some("num6Button"),
        '7' => Some("num7Button"),
        '8' => Some("num8Button"),
        '9' => Some("num9Button"),
        '.' => Some("decimalSeparatorButton"),
        '+' => Some("plusButton"),
        '-' => Some("minusButton"),
        '*' => Some("multiplyButton"),
        '/' => Some("divideButton"),
        _ => None,
    }
}

fn find_uia_by_aid(uia: &IUIAutomation, root: &IUIAutomationElement, aid: &str) -> Option<IUIAutomationElement> {
    unsafe {
        let cond = uia
            .CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(aid))
            .ok()?;
        root.FindFirst(TreeScope_Descendants, &cond).ok()
    }
}

fn calc_display_value(uia: &IUIAutomation, root: &IUIAutomationElement) -> Option<String> {
    let el = find_uia_by_aid(uia, root, "CalculatorResults")?;
    let name = unsafe { el.CurrentName() }
        .ok()
        .map(|s| String::from_utf16_lossy(&s))?;
    let trimmed = name.trim();
    let val = trimmed
        .strip_prefix("Display is ")
        .unwrap_or(trimmed)
        .replace(',', "")
        .trim()
        .to_string();
    (!val.is_empty()).then_some(val)
}

fn calculator_ui(t: &Target, expr: &str, cancel: &Arc<AtomicBool>) -> Result<String, String> {
    t.activate(cancel)?;
    let uia = automation()?;
    let mut root = None;
    wait_for(cancel, 600, || {
        let el = unsafe { uia.ElementFromHandle(t.h()) }.ok();
        if let Some(ref r) = el
            && find_uia_by_aid(&uia, r, "CalculatorResults").is_some()
        {
            root = el;
            return true;
        }
        false
    });
    let root = root.ok_or("Calculator controls are unavailable")?;
    let invoke = |aid: &str| -> Result<(), String> {
        t.check(cancel)?;
        let btn = find_uia_by_aid(&uia, &root, aid).ok_or_else(|| format!("Calculator button {aid} not found"))?;
        let pat = unsafe { btn.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) }
            .map_err(|_| format!("Calculator button {aid} cannot be invoked"))?;
        unsafe { pat.Invoke() }.map_err(|_| format!("Calculator button {aid} invoke failed"))?;
        std::thread::sleep(Duration::from_millis(20));
        Ok(())
    };
    invoke("clearButton")?;
    std::thread::sleep(Duration::from_millis(25));
    for ch in expr.chars() {
        let aid = calc_button_aid(ch).ok_or("Unsupported character for Calculator UI")?;
        invoke(aid)?;
    }
    invoke("equalButton")?;
    let mut result = None;
    let expected = crate::jarvis::calculate(expr);
    wait_for(cancel, 1200, || {
        if let Some(val) = calc_display_value(&uia, &root) {
            if expected.as_deref() == Some(val.as_str()) {
                result = Some(val);
                return true;
            }
            result = Some(val);
        }
        false
    });
    let actual = result.ok_or("Could not read Calculator result")?;
    if let Some(exp) = expected
        && actual != exp
    {
        return Err(format!("Calculator displayed {actual}, expected {exp}"));
    }
    Ok(format!("Calculator displays {actual}"))
}

pub(super) fn perform(t: &Target, action: &FastAction, mode: Mode, cancel: &Arc<AtomicBool>) -> Result<String, String> {
    use ActionKind::*;
    t.check(cancel)?;
    if !t.matches(&action.verify_exes) {
        return Err("Window does not match the requested application".into());
    }
    let h = t.h();
    match &action.kind {
        Write => write(t, &action.target, mode, cancel),
        CalculatorInput => calculator_ui(t, &action.target, cancel),
        UiControl(op) => super::ui_act::perform_ui_op(t, op, cancel),
        NewTab | CloseTab => tab(t, action.kind == NewTab, mode, cancel),
        NextTab | PrevTab | RestoreTab | BrowserBack | BrowserForward | BrowserRefresh | ScrollUp | ScrollDown => {
            browser_action(t, &action.kind, mode, cancel)
        }
        EditShortcut(cmd) => edit_shortcut(t, *cmd, mode, cancel),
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

    #[test]
    fn insertion_matches_checks_exact_unicode_newlines_and_selection() {
        assert!(insertion_matches("", "Hello World", "Hello World", Some("")));
        assert!(insertion_matches("", "Hello World\r", "Hello World", None));
        assert!(insertion_matches("a\r\nb", "a\nX\nb", "X\n", None));
        assert!(insertion_matches("नमस्ते ", "नमस्ते दुनिया", "दुनिया", Some("")));
        assert!(insertion_matches("hello old world", "hello new world", "new", Some("old")));
        // Arbitrary unrelated text change must NOT pass verification.
        assert!(!insertion_matches("hello", "something completely different", "world", Some("")));
        assert!(!insertion_matches("a", "b", "c", None));
    }

    #[test]
    fn uwp_aumid_mapping_requires_known_package_and_session_tracks_by_exe() {
        assert_eq!(aumid_exe("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), Some("calculatorapp"));
        assert_eq!(aumid_exe("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"), Some("notepad"));
        assert_eq!(aumid_exe("Calculator"), None);
    }
}
