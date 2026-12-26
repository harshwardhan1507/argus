//! UI Automation on the bound target only: ElementFromHandleBuildCache on each
//! of the target's top-level windows with one cache request (control view,
//! subtree), then `uia::to_ax`. Field values are read afterwards for plain
//! text fields only; a password field, and anything under one, is never read.
//!
//! A Store app is read from its CoreWindow (winlist::owner), never from the
//! frame host that draws every Store app.
//!
//! Acting never touches the pointer: InvokePattern, TogglePattern,
//! SelectionItemPattern, ExpandCollapsePattern, ValuePattern.SetValue and
//! SetFocus on the element the session picked from the table, and as the last
//! press choice LegacyIAccessible DoDefaultAction (classic Win32 controls with
//! none of those patterns). One action is chosen in `uia::plan_act`; never a
//! password field.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Accessibility, AxAction};
use freefall_client_core::privacy::{AxNode, TargetBinding};
use freefall_client_core::protocol::AxElement;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement,
    IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern, TreeScope_Subtree,
    UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId, UIA_ControlTypePropertyId,
    UIA_ExpandCollapsePatternId, UIA_HasKeyboardFocusPropertyId, UIA_HelpTextPropertyId, UIA_InvokePatternId,
    UIA_IsDialogPropertyId, UIA_IsEnabledPropertyId, UIA_IsPasswordPropertyId, UIA_LegacyIAccessiblePatternId,
    UIA_NamePropertyId, UIA_NativeWindowHandlePropertyId, UIA_PROPERTY_ID, UIA_ProcessIdPropertyId,
    UIA_SelectionItemPatternId, UIA_TogglePatternId, UIA_ValuePatternId, UIA_WindowIsModalPropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, WindowFromPoint};
use windows::core::{BSTR, Interface};

use super::probe;
use crate::uia::{self, Patterns, UiaAct, UiaElement, property};
use crate::winlist;

// The pure module's ids are the SDK's: checked when this compiles for Windows.
const _: () = {
    assert!(UIA_BoundingRectanglePropertyId.0 == property::BOUNDING_RECTANGLE);
    assert!(UIA_ProcessIdPropertyId.0 == property::PROCESS_ID);
    assert!(UIA_ControlTypePropertyId.0 == property::CONTROL_TYPE);
    assert!(UIA_NamePropertyId.0 == property::NAME);
    assert!(UIA_IsEnabledPropertyId.0 == property::IS_ENABLED);
    assert!(UIA_AutomationIdPropertyId.0 == property::AUTOMATION_ID);
    assert!(UIA_HelpTextPropertyId.0 == property::HELP_TEXT);
    assert!(UIA_IsPasswordPropertyId.0 == property::IS_PASSWORD);
    assert!(UIA_ClassNamePropertyId.0 == property::CLASS_NAME);
    assert!(UIA_WindowIsModalPropertyId.0 == property::WINDOW_IS_MODAL);
    assert!(UIA_IsDialogPropertyId.0 == property::IS_DIALOG);
    assert!(UIA_HasKeyboardFocusPropertyId.0 == property::HAS_KEYBOARD_FOCUS);
    assert!(UIA_NativeWindowHandlePropertyId.0 == property::NATIVE_WINDOW_HANDLE);
};

/// Bounds of one read, adapted from Opensky `windows-helper.cs` so large
/// Chromium/Electron trees cannot stall the session.
const MAX_NODES: usize = 512;
const MAX_DEPTH: usize = 32;
const UIA_TIMEOUT_MS: u32 = 1500;
const WALK_BUDGET: Duration = Duration::from_millis(600);
const PRESS_PATIENCE: Duration = Duration::from_millis(400);

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("uia: {what}: {e}")
}

/// A cached boolean property; false when it is not cached, not supported or
/// not a boolean.
unsafe fn cached_bool(e: &IUIAutomationElement, id: i32) -> bool {
    // SAFETY: a cached read on an element from this thread's UIA client.
    unsafe { e.GetCachedPropertyValue(UIA_PROPERTY_ID(id)) }
        .ok()
        .and_then(|v| bool::try_from(&v).ok())
        .unwrap_or(false)
}

/// Cached control type with a live fallback if the cached read fails.
unsafe fn read_control_type(e: &IUIAutomationElement) -> i32 {
    // SAFETY: cached then live property read on an element from this thread's UIA client.
    unsafe {
        e.CachedControlType()
            .or_else(|_| e.CurrentControlType())
            .map(|c| c.0)
            .unwrap_or(0)
    }
}

/// Cached `IsPassword` with a live fallback if the cached read fails.
unsafe fn read_is_password_opt(e: &IUIAutomationElement) -> Option<bool> {
    // SAFETY: cached then live property read on an element from this thread's UIA client.
    unsafe {
        e.CachedIsPassword()
            .or_else(|_| e.CurrentIsPassword())
            .map(|b| b.as_bool())
            .ok()
    }
}

/// Cached class name with a live fallback if the cached read fails.
unsafe fn read_class_name(e: &IUIAutomationElement) -> String {
    // SAFETY: cached then live property read on an element from this thread's UIA client.
    unsafe {
        e.CachedClassName()
            .or_else(|_| e.CurrentClassName())
            .map(|s| String::from_utf16_lossy(&s))
            .unwrap_or_default()
    }
}

pub struct WinAx {
    /// Background mode (#747): focus-stealing UIA actions are refused.
    background: bool,
    uia: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    /// Live elements + original screen rects of the last read, indexed by `UiaElement::handle`.
    store: Vec<(IUIAutomationElement, [i64; 4])>,
    last: Vec<UiaElement>,
}

impl WinAx {
    pub fn new(background: bool) -> Result<WinAx, String> {
        // SAFETY: COM is initialized (MTA) by win::init.
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
                .map_err(err("CUIAutomation"))?;
            if let Ok(uia2) = uia.cast::<IUIAutomation2>() {
                let _ = uia2.SetConnectionTimeout(UIA_TIMEOUT_MS);
                let _ = uia2.SetTransactionTimeout(UIA_TIMEOUT_MS);
            }
            let cache = uia.CreateCacheRequest().map_err(err("cache request"))?;
            for id in property::CACHED {
                cache.AddProperty(UIA_PROPERTY_ID(id)).map_err(err("cache property"))?;
            }
            for id in property::DIALOG {
                // An older system refuses IsDialog: the others still tell a dialog.
                let _ = cache.AddProperty(UIA_PROPERTY_ID(id));
            }
            cache.SetTreeScope(TreeScope_Subtree).map_err(err("tree scope"))?;
            cache
                .SetTreeFilter(&uia.ControlViewCondition().map_err(err("control view"))?)
                .map_err(err("tree filter"))?;
            Ok(WinAx {
                background,
                uia,
                cache,
                store: Vec::new(),
                last: Vec::new(),
            })
        }
    }

    /// Numbered actionable controls from the last accessibility read, for
    /// local click-through badges and fast index targeting.
    pub fn numbered_controls(&self) -> Vec<uia::NumberedControl> {
        uia::numbered_controls_from_tree(&self.last)
    }

    /// One cached element to the pure struct; its value read only when allowed.
    fn read(
        &mut self,
        e: &IUIAutomationElement,
        under_password: bool,
        depth: usize,
        deadline: Instant,
    ) -> Result<UiaElement, String> {
        // SAFETY: cached reads on an element from this thread's UIA client.
        unsafe {
            let control_type = read_control_type(e); // unknown: "group", never listed as a control
            let class_name = e
                .CachedClassName()
                .map(|s| String::from_utf16_lossy(&s))
                .unwrap_or_default();
            let is_dialog = cached_bool(e, property::IS_DIALOG);
            let is_modal = cached_bool(e, property::WINDOW_IS_MODAL);
            let is_dialog_like =
                is_dialog || is_modal || (control_type == uia::control::WINDOW && class_name == uia::DIALOG_CLASS);
            let cached_pw = e.CachedIsPassword().map(|b| b.as_bool()).ok();
            let current_pw = if cached_pw.is_none() && !uia::is_password_class_name(&class_name) {
                e.CurrentIsPassword().map(|b| b.as_bool()).ok()
            } else {
                None
            };
            let direct_children_pw: Vec<(i32, String, Option<bool>)> = if cached_pw.is_none()
                && current_pw.is_none()
                && !is_dialog_like
                && !uia::is_password_class_name(&class_name)
            {
                e.GetCachedChildren()
                    .ok()
                    .map(|children| {
                        let n = children.Length().unwrap_or(0);
                        let mut v = Vec::with_capacity(n.max(0) as usize);
                        for i in 0..n {
                            if let Ok(c) = children.GetElement(i) {
                                v.push((read_control_type(&c), read_class_name(&c), read_is_password_opt(&c)));
                            }
                        }
                        v
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let direct_refs: Vec<(i32, &str, Option<bool>)> = direct_children_pw
                .iter()
                .map(|(ct, cls, cpw)| (*ct, cls.as_str(), *cpw))
                .collect();
            let is_password =
                uia::resolve_is_password(cached_pw, current_pw, &class_name, is_dialog_like, &direct_refs);
            let r = e.CachedBoundingRectangle().unwrap_or_default();
            let screen_rect = [
                r.left as i64,
                r.top as i64,
                (r.right - r.left) as i64,
                (r.bottom - r.top) as i64,
            ];
            let mut out = UiaElement {
                handle: self.store.len(),
                control_type,
                name: e.CachedName().map(|s| String::from_utf16_lossy(&s)).unwrap_or_default(),
                automation_id: e
                    .CachedAutomationId()
                    .map(|s| String::from_utf16_lossy(&s))
                    .unwrap_or_default(),
                help_text: e
                    .CachedHelpText()
                    .map(|s| String::from_utf16_lossy(&s))
                    .unwrap_or_default(),
                is_enabled: e.CachedIsEnabled().map(|b| b.as_bool()).unwrap_or(false),
                is_password,
                has_keyboard_focus: e.CachedHasKeyboardFocus().map(|b| b.as_bool()).unwrap_or(false),
                native_window: e.CachedNativeWindowHandle().map(|h| h.0 as isize).unwrap_or(0),
                process_id: e.CachedProcessId().unwrap_or(0) as u32,
                class_name,
                is_dialog,
                is_modal,
                // Screen rect for now; mapped to frame pixels by `tree`.
                rect: screen_rect,
                ..Default::default()
            };
            self.store.push((e.clone(), screen_rect));
            if Instant::now() >= deadline {
                return Ok(out);
            }
            if uia::reads_value(control_type, is_password, under_password)
                && let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                && let Ok(v) = p.CurrentValue()
            {
                out.value = Some(uia::clip_value(&String::from_utf16_lossy(&v)));
            }
            if depth < MAX_DEPTH
                && self.store.len() < MAX_NODES
                && Instant::now() < deadline
                && let Ok(children) = e.GetCachedChildren()
            {
                let n = children.Length().unwrap_or(0);
                for i in 0..n {
                    if self.store.len() >= MAX_NODES || Instant::now() >= deadline {
                        break;
                    }
                    if let Ok(c) = children.GetElement(i) {
                        let child = self.read(&c, under_password || is_password, depth + 1, deadline)?;
                        out.children.push(child);
                    }
                }
            }
            Ok(out)
        }
    }

    fn patterns(e: &IUIAutomationElement) -> Patterns {
        // SAFETY: pattern queries on a live element; failures mean "not supported".
        unsafe {
            Patterns {
                invoke: e
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .is_ok(),
                toggle: e
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .is_ok(),
                selection_item: e
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    .is_ok(),
                expand_collapse: e
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                    .is_ok(),
                value: e
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .is_ok(),
                default_action: e
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
                    .and_then(|p| p.CurrentDefaultAction())
                    .is_ok_and(|a| !a.is_empty()),
            }
        }
    }
}

fn map_rects(e: &mut UiaElement, region: [f64; 4], frame: [u32; 2]) {
    let r = e.rect;
    e.rect = uia::frame_rect([r[0] as f64, r[1] as f64, r[2] as f64, r[3] as f64], region, frame);
    for c in &mut e.children {
        map_rects(c, region, frame);
    }
}

fn invoke_with_patience(pattern: IUIAutomationInvokePattern) -> Result<&'static str, String> {
    let raw = pattern.into_raw() as usize;
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        // SAFETY: WinAx lives in the process MTA; transferring one owned COM ref across MTA threads is valid.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let pat = IUIAutomationInvokePattern::from_raw(raw as *mut _);
            let _ = tx.send(pat.Invoke().map_err(|e| format!("uia: act: {e}")));
        }
    });
    match rx.recv_timeout(PRESS_PATIENCE) {
        Ok(Ok(())) => Ok("ax-press"),
        Ok(Err(e)) => {
            if e.contains("0x80131505") || e.contains("0x800705B4") || e.contains("0x8001011F") {
                Ok("ax-press-sent")
            } else {
                Err(e)
            }
        }
        Err(mpsc::RecvTimeoutError::Timeout) => Ok("ax-press-sent"),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err("uia: invoke helper stopped".into()),
    }
}

fn center_unoccluded(rect: [i64; 4], target: TargetBinding) -> bool {
    if rect[2] <= 0 || rect[3] <= 0 {
        return false;
    }
    let pt = POINT {
        x: (rect[0] + rect[2] / 2) as i32,
        y: (rect[1] + rect[3] / 2) as i32,
    };
    unsafe {
        let hit = WindowFromPoint(pt);
        if hit.0.is_null() {
            return false;
        }
        let root = GetAncestor(hit, GA_ROOT);
        let root = if root.0.is_null() { hit } else { root };
        let (owner_pid, _) = probe::owner_of(root);
        owner_pid == target.pid && probe::start_time(owner_pid) == Some(target.start_time)
    }
}

impl Accessibility for WinAx {
    fn foreground_target(&mut self) -> Option<(TargetBinding, String)> {
        super::desktop::Target::front().map(|t| (t.binding, t.exe))
    }

    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.store.clear();
        self.last.clear();
        if probe::start_time(target.pid) != Some(target.start_time) {
            return Err("uia: the target app exited".into());
        }
        let deadline = Instant::now() + WALK_BUDGET;
        // Only the target's own top-level windows: no other process is read.
        // File Explorer's desktop and taskbars are left out (winlist::ax_windows).
        let windows = probe::windows();
        let classes: Vec<(isize, String)> = winlist::paint_order(&windows, target)
            .into_iter()
            .rev()
            .map(|(hwnd, _)| (hwnd, probe::class_name(probe::hwnd(hwnd))))
            .collect();
        let classes: Vec<(isize, &str)> = classes.iter().map(|(h, c)| (*h, c.as_str())).collect();
        for hwnd in winlist::ax_windows(&classes) {
            if Instant::now() >= deadline || self.store.len() >= MAX_NODES {
                break;
            }
            // A Store app is read from its CoreWindow: the frame around it
            // belongs to the frame host, and to_ax drops other processes' nodes.
            let (pid, root) = probe::owner_of(probe::hwnd(hwnd));
            if pid != target.pid {
                continue; // changed owner between the list and the read
            }
            // SAFETY: a window of the target, checked just above.
            let root = match unsafe { self.uia.ElementFromHandleBuildCache(probe::hwnd(root), &self.cache) } {
                Ok(r) => r,
                Err(_) => continue, // closed between the list and the read
            };
            let mut e = self.read(&root, false, 0, deadline)?;
            map_rects(&mut e, region, frame);
            self.last.push(e);
        }
        // Keys in Background go to the target's focus window even while
        // another app is in front (UIA then reports no keyboard focus).
        if let Ok(h) = super::input::focus_window(target) {
            for e in &mut self.last {
                uia::mark_focus_window(e, h.0 as isize);
            }
        }
        let start = probe::memo_start_time();
        Ok(self.last.iter().map(|e| uia::to_ax(e, &start)).collect())
    }

    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        let start = probe::memo_start_time();
        let found = uia::locate(&self.last, element, &start, target)
            .ok_or("stale_target")?
            .clone();
        let (live, screen_rect) = self.store.get(found.handle).ok_or("stale_target")?.clone();
        // Pre-dispatch live verification (Opensky sameTarget / Probe):
        // ensure target PID, control type, name, enabled, non-password, and
        // screen rect all still agree right before invoking anything.
        if probe::start_time(target.pid) != Some(target.start_time) {
            return Err("stale_target".into());
        }
        unsafe {
            if live.CurrentProcessId().ok() != Some(target.pid as i32) {
                return Err("stale_target".into());
            }
            let live_class = live
                .CurrentClassName()
                .map(|s| String::from_utf16_lossy(&s))
                .unwrap_or_default();
            if live.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(true)
                || uia::is_password_class_name(&live_class)
            {
                return Err("secure_field".into());
            }
            if live.CurrentControlType().map(|c| c.0).ok() != Some(found.control_type) {
                return Err("stale_target".into());
            }
            let live_name = live
                .CurrentName()
                .map(|s| String::from_utf16_lossy(&s))
                .unwrap_or_default();
            if live_name != found.name {
                return Err("stale_target".into());
            }
            if live.CurrentIsOffscreen().map(|b| b.as_bool()).unwrap_or(true) {
                return Err("stale_target".into());
            }
            if !live.CurrentIsEnabled().map(|b| b.as_bool()).unwrap_or(false)
                && !matches!(action, AxAction::Focus)
            {
                return Err("element_disabled".into());
            }
            let live_rect: RECT = live.CurrentBoundingRectangle().map_err(|_| "stale_target")?;
            let lw = (live_rect.right - live_rect.left) as i64;
            let lh = (live_rect.bottom - live_rect.top) as i64;
            let close = |a: i64, b: i64| (a - b).abs() <= 4;
            if !close(live_rect.left as i64, screen_rect[0])
                || !close(live_rect.top as i64, screen_rect[1])
                || !close(lw, screen_rect[2])
                || !close(lh, screen_rect[3])
            {
                return Err("stale_target".into());
            }
            if !self.background && !center_unoccluded([live_rect.left as i64, live_rect.top as i64, lw, lh], target) {
                return Err("stale_target".into());
            }
        }
        let mut e = found;
        e.patterns = Self::patterns(&live);
        if matches!(action, AxAction::Press)
            && !e.is_password
            && matches!(
                uia::role(e.control_type),
                "button" | "link" | "tab" | "menuitem" | "checkbox" | "radio" | "row"
            )
            && !e.patterns.invoke
            && !e.patterns.toggle
            && !e.patterns.selection_item
            && !e.patterns.expand_collapse
            && !e.patterns.default_action
        {
            return Err("pointer_required: element has no UIA invoke pattern".into());
        }
        // The current text, to append to (never read for a password field:
        // plan_act refuses those before anything is read or written).
        let current = if matches!(action, AxAction::Insert(_)) && !e.is_password {
            // SAFETY: ValuePattern on a live, non-password element of the target.
            unsafe {
                let p = live
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok();
                if let Some(p) = &p
                    && p.CurrentIsReadOnly().map(|b| b.as_bool()).unwrap_or(true)
                {
                    return Err("bad_command: the field is read-only".into());
                }
                p.and_then(|p| p.CurrentValue().ok())
                    .map(|v| String::from_utf16_lossy(&v))
            }
        } else {
            None
        };
        let act = uia::plan_act(&e, action, current.as_deref(), self.background)?;
        // SAFETY: pattern calls on a live element of the bound target.
        match &act {
            UiaAct::Invoke => {
                let pattern = unsafe { live.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) }
                    .map_err(err("act"))?;
                return invoke_with_patience(pattern);
            }
            UiaAct::Toggle => unsafe {
                live.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .and_then(|p| p.Toggle())
            }
            .map_err(err("act"))?,
            UiaAct::Select => unsafe {
                live.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    .and_then(|p| p.Select())
            }
            .map_err(err("act"))?,
            UiaAct::Expand => unsafe {
                live.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                    .and_then(|p| p.Expand())
            }
            .map_err(err("act"))?,
            UiaAct::DefaultAction => unsafe {
                live.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
                    .and_then(|p| p.DoDefaultAction())
            }
            .map_err(err("act"))?,
            UiaAct::Focus => unsafe { live.SetFocus() }.map_err(err("act"))?,
            UiaAct::SetValue(v) => unsafe {
                let p = live
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .map_err(err("act"))?;
                p.SetValue(&BSTR::from(v.as_str())).map_err(err("act"))?;
                let actual = p
                    .CurrentValue()
                    .map(|s| String::from_utf16_lossy(&s))
                    .unwrap_or_default();
                if actual != *v && !actual.ends_with(v.as_str()) {
                    return Err("value_unverified: field did not retain inserted text".into());
                }
            },
        }
        Ok(act.via())
    }
}
