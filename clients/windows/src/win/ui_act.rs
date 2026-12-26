//! Reusable local UIA interaction engine for Windows applications and browsers.
//!
//! Uses bounded cached tree walks, Opensky-adapted control identity checks,
//! protected-field classification (`FieldProtection`), mid-typing focus
//! continuity verification, and observable post-action outcome checks.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use freefall_client_core::backend::Input;
use freefall_client_core::plan::PlannedEvent;
use freefall_client_core::protocol::Mode;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement,
    IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTextPattern, IUIAutomationTogglePattern,
    IUIAutomationValuePattern, TreeScope_Descendants, TreeScope_Subtree, UIA_AutomationIdPropertyId,
    UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId, UIA_ControlTypePropertyId, UIA_DocumentControlTypeId,
    UIA_ExpandCollapsePatternId, UIA_HasKeyboardFocusPropertyId, UIA_HelpTextPropertyId, UIA_InvokePatternId,
    UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId, UIA_LegacyIAccessiblePatternId,
    UIA_NamePropertyId, UIA_SelectionItemPatternId, UIA_TextPatternId, UIA_TogglePatternId,
    UIA_ValuePatternId, UIA_ValueValuePropertyId,
};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, WindowFromPoint};
use windows::core::Interface;

use super::desktop::Target;
use super::{input, probe};
use crate::jarvis::{UiControlOp, literal_needs_approval};
use crate::uia;

const MAX_CONTROLS_SCAN: usize = 2000;
const MAX_SCAN_DEPTH: usize = 52;
const SCAN_BUDGET_MS: u64 = 1000;

#[derive(Clone)]
pub(crate) struct UiControl {
    pub element: IUIAutomationElement,
    pub role: &'static str,
    #[allow(dead_code)]
    pub control_type: i32,
    pub name: String,
    pub aid: String,
    pub help: String,
    pub class_name: String,
    pub rect: [i64; 4],
    pub enabled: bool,
    pub invoke: bool,
    pub select: bool,
    pub toggle: bool,
    pub expand: bool,
    pub value: bool,
    pub value_text: String,
    pub legacy: bool,
    pub runtime_id: Vec<i32>,
}

impl UiControl {
    pub(crate) fn label(&self) -> &str {
        if !self.name.is_empty() {
            &self.name
        } else if !self.help.is_empty() {
            &self.help
        } else {
            &self.aid
        }
    }

    #[allow(dead_code)]
    pub(crate) fn has_press_pattern(&self) -> bool {
        self.invoke || self.select || self.toggle || self.expand || self.legacy
    }
}

pub(crate) enum MatchOutcome<'a> {
    Unique(&'a UiControl),
    Ambiguous(Vec<String>),
    None,
}

fn new_uia() -> Result<IUIAutomation, String> {
    unsafe {
        let uia: IUIAutomation = windows::Win32::System::Com::CoCreateInstance(
            &CUIAutomation8,
            None,
            windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
        )
        .or_else(|_| {
            windows::Win32::System::Com::CoCreateInstance(
                &CUIAutomation,
                None,
                windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
            )
        })
        .map_err(|_| "Windows UI Automation is unavailable".to_string())?;
        if let Ok(uia2) = uia.cast::<IUIAutomation2>() {
            let _ = uia2.SetConnectionTimeout(1500);
            let _ = uia2.SetTransactionTimeout(1500);
        }
        Ok(uia)
    }
}

fn build_cache(uia: &IUIAutomation) -> Result<IUIAutomationCacheRequest, String> {
    unsafe {
        let cache = uia
            .CreateCacheRequest()
            .map_err(|_| "Could not create UIA cache request".to_string())?;
        for prop in [
            UIA_ControlTypePropertyId,
            UIA_NamePropertyId,
            UIA_AutomationIdPropertyId,
            UIA_HelpTextPropertyId,
            UIA_ClassNamePropertyId,
            UIA_IsEnabledPropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_IsPasswordPropertyId,
            UIA_HasKeyboardFocusPropertyId,
            UIA_BoundingRectanglePropertyId,
            UIA_ValueValuePropertyId,
        ] {
            let _ = cache.AddProperty(prop);
        }
        let _ = cache.SetTreeScope(TreeScope_Subtree);
        if let Ok(view) = uia.ControlViewCondition() {
            let _ = cache.SetTreeFilter(&view);
        }
        Ok(cache)
    }
}

fn runtime_id(el: &IUIAutomationElement) -> Vec<i32> {
    unsafe {
        let Ok(sa) = el.GetRuntimeId() else {
            return Vec::new();
        };
        if sa.is_null() {
            return Vec::new();
        }
        let ptr = (*sa).pvData as *const i32;
        let len = (*sa).rgsabound[0].cElements as usize;
        let out = if !ptr.is_null() && len > 0 && len <= 64 {
            std::slice::from_raw_parts(ptr, len).to_vec()
        } else {
            Vec::new()
        };
        let _ = windows::Win32::System::Ole::SafeArrayDestroy(sa);
        out
    }
}

fn element_rect(el: &IUIAutomationElement, cached: bool) -> Option<[i64; 4]> {
    let r: RECT = unsafe {
        if cached {
            el.CachedBoundingRectangle().ok()?
        } else {
            el.CurrentBoundingRectangle().ok()?
        }
    };
    let w = (r.right - r.left) as i64;
    let h = (r.bottom - r.top) as i64;
    (w > 0 && h > 0 && r.left.abs() <= 1_000_000 && r.top.abs() <= 1_000_000).then_some([
        r.left as i64,
        r.top as i64,
        w,
        h,
    ])
}

fn read_control_meta(el: &IUIAutomationElement) -> Option<UiControl> {
    unsafe {
        let ct = el.CachedControlType().ok()?.0;
        let class_name = el
            .CachedClassName()
            .map(|s| String::from_utf16_lossy(&s))
            .unwrap_or_default();
        let pw = el.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(true);
        if pw || uia::is_password_class_name(&class_name) {
            return None;
        }
        let offscreen = el.CachedIsOffscreen().map(|b| b.as_bool()).unwrap_or(true);
        if offscreen {
            return None;
        }
        let rect = element_rect(el, true)?;
        let role = uia::role(ct);
        let enabled = el.CachedIsEnabled().map(|b| b.as_bool()).unwrap_or(false);
        let name = el
            .CachedName()
            .map(|s| String::from_utf16_lossy(&s).trim().to_string())
            .unwrap_or_default();
        let aid = el
            .CachedAutomationId()
            .map(|s| String::from_utf16_lossy(&s).trim().to_string())
            .unwrap_or_default();
        let help = el
            .CachedHelpText()
            .map(|s| String::from_utf16_lossy(&s).trim().to_string())
            .unwrap_or_default();
        let value_text = el
            .GetCachedPropertyValue(UIA_ValueValuePropertyId)
            .ok()
            .map(|v| v.to_string())
            .unwrap_or_default();
        let invoke = el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId).is_ok();
        let select = el
            .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            .is_ok();
        let toggle = el.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId).is_ok();
        let expand = el
            .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
            .is_ok();
        let value = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).is_ok();
        let legacy = el
            .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
            .is_ok();
        Some(UiControl {
            element: el.clone(),
            role,
            control_type: ct,
            name,
            aid,
            help,
            class_name,
            rect,
            enabled,
            invoke,
            select,
            toggle,
            expand,
            value,
            value_text,
            legacy,
            runtime_id: runtime_id(el),
        })
    }
}

pub(crate) fn discover_target_controls(t: &Target, cancel: &AtomicBool) -> Result<Vec<UiControl>, String> {
    let uia = new_uia()?;
    discover_controls(&uia, t, cancel)
}

pub(crate) fn discover_controls(
    uia: &IUIAutomation,
    t: &Target,
    cancel: &AtomicBool,
) -> Result<Vec<UiControl>, String> {
    let is_browser = matches!(t.exe.as_str(), "chrome" | "msedge" | "firefox" | "brave");
    let cache = build_cache(uia)?;
    let walk_once = |uia: &IUIAutomation| -> Result<Vec<UiControl>, String> {
        let root = unsafe { uia.ElementFromHandleBuildCache(probe::hwnd(t.hwnd), &cache) }
            .map_err(|_| "Could not read target window controls".to_string())?;
        let deadline = Instant::now() + Duration::from_millis(SCAN_BUDGET_MS);
        let mut out = Vec::new();
        let mut stack: Vec<(IUIAutomationElement, usize)> = vec![(root, 0)];
        let mut visited = 0usize;
        while let Some((node, depth)) = stack.pop() {
            if cancel.load(Ordering::Acquire) {
                return Err("Request cancelled".into());
            }
            if Instant::now() >= deadline || visited >= MAX_CONTROLS_SCAN {
                break;
            }
            visited += 1;
            let pw = unsafe { node.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(false) };
            let cls = unsafe {
                node.CachedClassName()
                    .map(|s| String::from_utf16_lossy(&s))
                    .unwrap_or_default()
            };
            if pw || uia::is_password_class_name(&cls) {
                continue; // never descend into password subtrees
            }
            if let Some(ctrl) = read_control_meta(&node)
                && (!ctrl.name.is_empty()
                    || !ctrl.aid.is_empty()
                    || !ctrl.help.is_empty()
                    || matches!(ctrl.role, "field" | "combobox" | "link" | "button" | "listitem" | "tab"))
            {
                out.push(ctrl);
            }
            if depth < MAX_SCAN_DEPTH
                && let Ok(children) = unsafe { node.GetCachedChildren() }
            {
                let n = unsafe { children.Length().unwrap_or(0) };
                for i in (0..n).rev() {
                    if let Ok(c) = unsafe { children.GetElement(i) } {
                        stack.push((c, depth + 1));
                    }
                }
            }
        }
        Ok(out)
    };
    let mut controls = walk_once(uia)?;
    let has_web_content = controls
        .iter()
        .any(|c| matches!(c.role, "link" | "document") && c.rect[1] >= 120);
    if is_browser && (controls.len() <= 32 || !has_web_content) {
        // Wake Chromium's lazy accessibility tree by probing Document descendants, then re-read once.
        if let Ok(root) = unsafe { uia.ElementFromHandle(probe::hwnd(t.hwnd)) }
            && let Ok(cond) = unsafe {
                uia.CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &windows::Win32::System::Variant::VARIANT::from(UIA_DocumentControlTypeId.0),
                )
            }
            && let Ok(doc) = unsafe { root.FindFirst(TreeScope_Descendants, &cond) }
        {
            let _ = unsafe { doc.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) };
            std::thread::sleep(Duration::from_millis(110));
            if let Ok(refreshed) = walk_once(uia)
                && refreshed.len() > controls.len()
            {
                controls = refreshed;
            }
        }
    }
    Ok(controls)
}

pub(crate) fn score_label_match(label: &str, query: &str) -> u32 {
    let l = label.trim().to_ascii_lowercase();
    let q = query.trim().to_ascii_lowercase();
    if l.is_empty() || q.is_empty() {
        return 0;
    }
    if l == q {
        return 100;
    }
    if l.starts_with(&q) || l.split_whitespace().any(|w| w == q) {
        return 80;
    }
    if l.contains(&q) {
        return 60;
    }
    0
}

pub(crate) fn match_candidate<'a>(
    controls: &'a [UiControl],
    query: &str,
    wanted_roles: &[&str],
) -> MatchOutcome<'a> {
    let mut best_score = 0u32;
    let mut best: Vec<&'a UiControl> = Vec::new();
    for c in controls {
        if !c.enabled || (!wanted_roles.is_empty() && !wanted_roles.contains(&c.role)) {
            continue;
        }
        let s = [c.name.as_str(), c.help.as_str(), c.aid.as_str()]
            .into_iter()
            .map(|cand| score_label_match(cand, query))
            .max()
            .unwrap_or(0);
        if s == 0 {
            continue;
        }
        if s > best_score {
            best_score = s;
            best.clear();
            best.push(c);
        } else if s == best_score {
            best.push(c);
        }
    }
    match best.len() {
        0 => MatchOutcome::None,
        1 => MatchOutcome::Unique(best[0]),
        _ => {
            // Deduplicate overlapping nested controls with the same center (e.g. a link wrapping text).
            let mut distinct: Vec<&'a UiControl> = Vec::new();
            for item in best {
                let cx = item.rect[0] + item.rect[2] / 2;
                let cy = item.rect[1] + item.rect[3] / 2;
                if !distinct.iter().any(|prev| {
                    let px = prev.rect[0] + prev.rect[2] / 2;
                    let py = prev.rect[1] + prev.rect[3] / 2;
                    (px - cx).abs() <= 16 && (py - cy).abs() <= 16
                }) {
                    distinct.push(item);
                }
            }
            if distinct.len() == 1 {
                MatchOutcome::Unique(distinct[0])
            } else {
                let names: Vec<String> = distinct
                    .into_iter()
                    .map(|c| c.label().to_string())
                    .filter(|s| !s.is_empty())
                    .take(5)
                    .collect();
                MatchOutcome::Ambiguous(names)
            }
        }
    }
}

fn center_unoccluded(rect: [i64; 4], t: &Target) -> bool {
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
        root == probe::hwnd(t.hwnd) || probe::owner_of(root).0 == t.binding.pid
    }
}

fn click_point(t: &Target, rect: [i64; 4], cancel: &Arc<AtomicBool>) -> Result<(), String> {
    if !center_unoccluded(rect, t) {
        return Err("Target control is covered by another window".into());
    }
    let x = (rect[0] + rect[2] / 2) as f64;
    let y = (rect[1] + rect[3] / 2) as f64;
    let mut driver = input::WinInput::default();
    driver.set_cancel_flag(cancel.clone());
    let events = [
        PlannedEvent::MouseMove { x, y },
        PlannedEvent::MouseDown {
            button: freefall_client_core::lines::Button::Left,
        },
        PlannedEvent::MouseUp {
            button: freefall_client_core::lines::Button::Left,
        },
    ];
    driver.post(&events, Mode::Drive, Some(t.binding))?;
    let _ = driver.release_all();
    Ok(())
}

pub(crate) fn activate_control(t: &Target, ctrl: &UiControl, cancel: &Arc<AtomicBool>) -> Result<(), String> {
    unsafe {
        if ctrl.element.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(true) {
            return Err("Refused interaction with a protected password control".into());
        }
        if !ctrl.element.CurrentIsEnabled().map(|b| b.as_bool()).unwrap_or(false) {
            return Err("The target control is disabled".into());
        }
    }
    let before_title = probe::title(t.hwnd);
    let mut via_uia = false;
    unsafe {
        if ctrl.invoke
            && let Ok(pat) = ctrl.element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            && pat.Invoke().is_ok()
        {
            via_uia = true;
        } else if ctrl.select
            && let Ok(pat) = ctrl
                .element
                .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            && pat.Select().is_ok()
        {
            via_uia = true;
        } else if ctrl.toggle
            && let Ok(pat) = ctrl.element.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
            && pat.Toggle().is_ok()
        {
            via_uia = true;
        } else if ctrl.expand
            && let Ok(pat) = ctrl
                .element
                .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
            && pat.Expand().is_ok()
        {
            via_uia = true;
        } else if ctrl.legacy
            && let Ok(pat) = ctrl
                .element
                .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
            && pat.DoDefaultAction().is_ok()
        {
            via_uia = true;
        }
    }
    if !via_uia {
        click_point(t, ctrl.rect, cancel)?;
    }
    std::thread::sleep(Duration::from_millis(120));
    let _after_title = probe::title(t.hwnd);
    let _ = before_title;
    Ok(())
}

pub(crate) fn perform_ui_op(
    t: &Target,
    op: &UiControlOp,
    cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    t.check(cancel)?;
    t.activate(cancel)?;
    let uia = new_uia()?;
    let controls = discover_controls(&uia, t, cancel)?;
    match op {
        UiControlOp::ClickNamed(query) | UiControlOp::SelectNamed(query) => {
            let roles = if matches!(op, UiControlOp::SelectNamed(_)) {
                &["listitem", "button", "radio", "tab", "link", "menuitem"][..]
            } else {
                &["button", "link", "tab", "menuitem", "checkbox", "radio", "listitem"][..]
            };
            match match_candidate(&controls, query, roles) {
                MatchOutcome::Unique(ctrl) => {
                    let lbl = ctrl.label().to_string();
                    activate_control(t, ctrl, cancel)?;
                    Ok(format!("Activated {lbl}"))
                }
                MatchOutcome::Ambiguous(names) => Err(format!(
                    "Multiple controls match '{query}': {}. Be more specific.",
                    names.join(", ")
                )),
                MatchOutcome::None => {
                    // Fallback across all non-password enabled controls with label match.
                    match match_candidate(&controls, query, &[]) {
                        MatchOutcome::Unique(ctrl) => {
                            let lbl = ctrl.label().to_string();
                            activate_control(t, ctrl, cancel)?;
                            Ok(format!("Activated {lbl}"))
                        }
                        MatchOutcome::Ambiguous(names) => Err(format!(
                            "Multiple controls match '{query}': {}. Be more specific.",
                            names.join(", ")
                        )),
                        MatchOutcome::None => Err(format!("No visible control matched '{query}'")),
                    }
                }
            }
        }
        UiControlOp::FocusField(query) => {
            let field_query = normalize_field_query(query);
            match match_candidate(&controls, &field_query, &["field", "combobox", "document"]) {
                MatchOutcome::Unique(ctrl) => {
                    ensure_ordinary_editable(&uia, &ctrl.element, t.binding.pid)?;
                    focus_element(&ctrl.element, t, ctrl.rect, cancel)?;
                    Ok(format!("Focused {}", ctrl.label()))
                }
                MatchOutcome::Ambiguous(names) => Err(format!(
                    "Multiple input fields match '{query}': {}",
                    names.join(", ")
                )),
                MatchOutcome::None => Err(format!("No editable field matched '{query}'")),
            }
        }
        UiControlOp::TypeInField { field, text } => {
            let low = field.to_ascii_lowercase();
            let wants_address = low.contains("address") || low.contains("url") || low.contains("omnibox");
            let is_search = low.contains("search");
            let field_query = normalize_field_query(field);
            let roles = &["field", "combobox"];
            let scoped: Vec<UiControl> = if is_search && !wants_address {
                controls
                    .iter()
                    .filter(|c| {
                        c.class_name != "OmniboxViewViews"
                            && c.aid != "view_1012"
                            && !c.name.eq_ignore_ascii_case("Address and search bar")
                    })
                    .cloned()
                    .collect()
            } else {
                controls.clone()
            };
            let ctrl_ref = match match_candidate(&scoped, &field_query, roles) {
                MatchOutcome::Unique(c) => c,
                MatchOutcome::Ambiguous(names) => {
                    return Err(format!("Multiple fields match '{field}': {}", names.join(", ")));
                }
                MatchOutcome::None if is_search => {
                    // Check search-labeled buttons/fields inside the page content before failing.
                    match match_candidate(&scoped, "search", &["field", "combobox", "button"]) {
                        MatchOutcome::Unique(c) => c,
                        _ => return Err(format!("No editable field matched '{field}'")),
                    }
                }
                MatchOutcome::None => return Err(format!("No editable field matched '{field}'")),
            };
            type_verified_into_control(&uia, t, ctrl_ref, text, is_search, cancel)
        }
        UiControlOp::ClickOrdinal { ordinal, kind_hint } => {
            let items = ordinal_candidates(&controls, kind_hint);
            let Some(ctrl) = items.get(ordinal.saturating_sub(1)) else {
                return Err(format!("Could not find {kind_hint} #{ordinal} on the active window"));
            };
            let lbl = ctrl.label().to_string();
            activate_control(t, ctrl, cancel)?;
            Ok(format!("Selected {lbl}"))
        }
        UiControlOp::ReadResult => read_visible_result(&controls, t),
    }
}

pub(crate) fn normalize_field_query(raw: &str) -> String {
    let l = raw.trim().to_ascii_lowercase();
    if l.contains("address") || l.contains("url") || l.contains("omnibox") {
        return "Address and search bar".into();
    }
    if l.contains("search") {
        return "Search".into();
    }
    raw.trim().to_string()
}

pub(crate) fn ordinal_candidates<'a>(controls: &'a [UiControl], kind_hint: &str) -> Vec<&'a UiControl> {
    let content_only = matches!(kind_hint, "result" | "video" | "link" | "item" | "article");
    let doc_y = controls
        .iter()
        .filter(|c| c.role == "document" && c.rect[2] > 200)
        .map(|c| c.rect[1])
        .min();
    let min_y = if content_only {
        doc_y.map(|y| y + 55).unwrap_or(200)
    } else {
        0
    };
    let mut list: Vec<&'a UiControl> = controls
        .iter()
        .filter(|c| {
            c.enabled
                && c.rect[1] >= min_y
                && !c.name.is_empty()
                && match kind_hint {
                    "button" => c.role == "button",
                    "tab" => c.role == "tab",
                    "link" => c.role == "link",
                    "result" | "video" => {
                        let nlow = c.name.to_ascii_lowercase();
                        matches!(c.role, "link" | "listitem")
                            && c.rect[2] >= 120
                            && c.rect[3] <= 140
                            && c.name.len() >= 8
                            && !nlow.contains("youtube video player")
                            && !nlow.contains("watch on youtube")
                            && !nlow.contains("sponsored")
                            && !nlow.contains("google one")
                            && !matches!(
                                nlow.as_str(),
                                "home"
                                    | "shorts"
                                    | "subscriptions"
                                    | "you"
                                    | "history"
                                    | "all"
                                    | "skip navigation"
                                    | "all bookmarks"
                                    | "sign in"
                                    | "trending"
                                    | "music"
                                    | "gaming"
                                    | "youtube"
                            )
                    }
                    _ => matches!(c.role, "link" | "listitem" | "button" | "tab" | "row"),
                }
        })
        .collect();
    list.sort_by_key(|c| (c.rect[1] / 24, c.rect[0]));
    // Deduplicate overlapping child/sibling links within the same card row/tile.
    let mut dedup: Vec<&'a UiControl> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    for item in list {
        let key = item.name.to_ascii_lowercase();
        if !seen_names.insert(key) {
            continue;
        }
        let cx = item.rect[0] + item.rect[2] / 2;
        let cy = item.rect[1] + item.rect[3] / 2;
        if dedup
            .iter()
            .any(|p| (p.rect[1] + p.rect[3] / 2 - cy).abs() <= 45 && (p.rect[0] + p.rect[2] / 2 - cx).abs() <= 140)
        {
            continue;
        }
        dedup.push(item);
    }
    if kind_hint == "video" {
        let watch_links: Vec<&'a UiControl> = dedup
            .iter()
            .copied()
            .filter(|c| {
                let v = c.value_text.to_ascii_lowercase();
                v.contains("/watch?v=") || v.contains("youtube.com/watch")
            })
            .collect();
        if !watch_links.is_empty() {
            return watch_links;
        }
    }
    dedup
}

pub(crate) fn ensure_ordinary_editable(
    uia: &IUIAutomation,
    el: &IUIAutomationElement,
    pid: u32,
) -> Result<(), String> {
    if input::is_password_or_under(uia, el, pid) {
        return Err("Refused typing into a protected or uncertain field".into());
    }
    Ok(())
}

pub(crate) fn focus_element(
    el: &IUIAutomationElement,
    t: &Target,
    rect: [i64; 4],
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    unsafe {
        let _ = el.SetFocus();
    }
    for _ in 0..8 {
        if cancel.load(Ordering::Acquire) {
            return Err("Request cancelled".into());
        }
        if unsafe { el.CurrentHasKeyboardFocus().map(|b| b.as_bool()).unwrap_or(false) } && t.foreground() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    click_point(t, rect, cancel)?;
    for _ in 0..10 {
        if cancel.load(Ordering::Acquire) {
            return Err("Request cancelled".into());
        }
        if unsafe { el.CurrentHasKeyboardFocus().map(|b| b.as_bool()).unwrap_or(false) } && t.foreground() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Err("Target input field did not acquire keyboard focus".into())
}

pub(crate) fn type_verified_into_control(
    uia: &IUIAutomation,
    t: &Target,
    ctrl: &UiControl,
    text: &str,
    submit: bool,
    cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    if literal_needs_approval(text) && !submit {
        return Err("Confirmation required before typing sensitive text outside Notepad".into());
    }
    ensure_ordinary_editable(uia, &ctrl.element, t.binding.pid)?;
    focus_element(&ctrl.element, t, ctrl.rect, cancel)?;
    let expected_rid = if !ctrl.runtime_id.is_empty() {
        ctrl.runtime_id.clone()
    } else {
        runtime_id(&ctrl.element)
    };
    let anchor_rect = element_rect(&ctrl.element, false).unwrap_or(ctrl.rect);
    let verify_focused = || -> Result<(), String> {
        if !t.foreground() {
            return Err("Aborted typing: window lost focus".into());
        }
        let focused = unsafe { uia.GetFocusedElement() }.map_err(|_| "Focused field became unavailable".to_string())?;
        ensure_ordinary_editable(uia, &focused, t.binding.pid)?;
        if !expected_rid.is_empty() {
            let cur_rid = runtime_id(&focused);
            if !cur_rid.is_empty() && cur_rid != expected_rid {
                return Err("Aborted typing: focused control changed mid-entry".into());
            }
        }
        if let Some(cur_rect) = element_rect(&focused, false)
            && ((cur_rect[0] - anchor_rect[0]).abs() > 64 || (cur_rect[1] - anchor_rect[1]).abs() > 24)
        {
            return Err("Aborted typing: field position shifted unexpectedly".into());
        }
        Ok(())
    };
    verify_focused()?;

    let mut driver = input::WinInput::default();
    driver.set_cancel_flag(cancel.clone());
    driver.pin_window(t.hwnd);
    if submit {
        // Select existing query and replace so prior searches do not concatenate.
        let clear = [
            PlannedEvent::KeyDown { key: "ctrl".into() },
            PlannedEvent::KeyDown { key: "a".into() },
            PlannedEvent::KeyUp { key: "a".into() },
            PlannedEvent::KeyUp { key: "ctrl".into() },
            PlannedEvent::KeyDown {
                key: "backspace".into(),
            },
            PlannedEvent::KeyUp {
                key: "backspace".into(),
            },
        ];
        driver.post(&clear, Mode::Drive, Some(t.binding))?;
        std::thread::sleep(Duration::from_millis(25));
        verify_focused()?;
    }

    // Type in short verified chunks so any focus drift aborts immediately before leaking text.
    let chars: Vec<char> = text.chars().collect();
    for chunk in chars.chunks(6) {
        verify_focused()?;
        let s: String = chunk.iter().collect();
        driver.post(&[PlannedEvent::Unicode { text: s }], Mode::Drive, Some(t.binding))?;
    }
    let _ = driver.release_all();
    verify_focused()?;

    // Verify entered text in the focused field before deciding whether to submit.
    if let Ok(vp) = unsafe { ctrl.element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
        && let Ok(val) = unsafe { vp.CurrentValue() }
    {
        let actual = String::from_utf16_lossy(&val);
        if !actual.to_ascii_lowercase().contains(&text.to_ascii_lowercase()) {
            return Err("Could not verify typed text in target field".into());
        }
    }

    if submit {
        let prev_title = probe::title(t.hwnd);
        verify_focused()?;
        let ret = [
            PlannedEvent::KeyDown { key: "return".into() },
            PlannedEvent::KeyUp { key: "return".into() },
        ];
        driver.post(&ret, Mode::Drive, Some(t.binding))?;
        let _ = driver.release_all();
        // Wait briefly for title/URL state update on submit.
        let q_low = text.to_ascii_lowercase();
        let deadline = Instant::now() + Duration::from_millis(1600);
        while Instant::now() < deadline && !cancel.load(Ordering::Acquire) {
            let now_title = probe::title(t.hwnd);
            if now_title != prev_title || now_title.to_ascii_lowercase().contains(&q_low) {
                return Ok(format!("Searched for {text}"));
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        return Ok(format!("Submitted '{text}' in {}", ctrl.label()));
    }
    Ok(format!("Typed into {}", ctrl.label()))
}

fn read_visible_result(controls: &[UiControl], t: &Target) -> Result<String, String> {
    if let Some(calc) = controls.iter().find(|c| c.aid == "CalculatorResults") {
        let res = calc
            .name
            .strip_prefix("Display is ")
            .unwrap_or(&calc.name)
            .trim()
            .to_string();
        return Ok(format!("Result is {res}"));
    }
    if let Some(field) = controls.iter().find(|c| c.role == "field" && c.value)
        && let Ok(vp) = unsafe { field.element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
        && let Ok(val) = unsafe { vp.CurrentValue() }
    {
        let txt = String::from_utf16_lossy(&val).trim().to_string();
        if !txt.is_empty() {
            return Ok(format!("Visible value: {}", txt.chars().take(120).collect::<String>()));
        }
    }
    let title = probe::title(t.hwnd);
    if !title.is_empty() {
        Ok(format!("Active window: {title}"))
    } else {
        Err("No readable result found on the active window".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_query_normalizes_search_and_address_terms() {
        assert_eq!(normalize_field_query("the visible search field"), "Search");
        assert_eq!(normalize_field_query("search bar"), "Search");
        assert_eq!(normalize_field_query("address bar"), "Address and search bar");
        assert_eq!(normalize_field_query("Username"), "Username");
    }

    #[test]
    fn label_match_prefers_exact_over_prefix_and_substring() {
        assert_eq!(score_label_match("Search", "search"), 100);
        assert_eq!(score_label_match("Search YouTube", "search"), 80);
        assert_eq!(score_label_match("Voice Search", "search"), 80);
        assert_eq!(score_label_match("Subsearchbox", "search"), 60);
        assert_eq!(score_label_match("Settings", "search"), 0);
    }
}
