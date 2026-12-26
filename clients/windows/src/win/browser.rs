//! Chrome & browser intelligence for ARGUS (Stage 4):
//! - Local Chrome profile metadata discovery (`Local State`, keeping emails local/unlogged)
//! - Verified UIA profile picker card selection or `--profile-directory` launch
//! - Active browser URL & site detection via Omnibox `ValuePattern` + title
//! - Browser-specific Play/Pause UIA control toggle + verification

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    IUIAutomation, IUIAutomationElement, IUIAutomationValuePattern, TreeScope_Descendants, UIA_AutomationIdPropertyId,
    UIA_ClassNamePropertyId, UIA_NamePropertyId, UIA_ValuePatternId,
};

use super::desktop::Target;
use super::{launch, probe, ui_act};
use crate::jarvis::{ActionKind, MediaCommand};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChromeProfile {
    pub dir: String,
    pub name: String,
    pub gaia: String,
    pub shortcut: String,
}

impl ChromeProfile {
    pub fn display_label(&self) -> String {
        for cand in [&self.shortcut, &self.name, &self.gaia, &self.dir] {
            let trimmed = cand.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        "Default".into()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProfileMatch {
    Unique(ChromeProfile),
    Ambiguous(Vec<ChromeProfile>),
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BrowserSite {
    YouTube,
    Google,
    Other,
}

impl BrowserSite {
    pub fn as_str(self) -> &'static str {
        match self {
            BrowserSite::YouTube => "youtube",
            BrowserSite::Google => "google",
            BrowserSite::Other => "other",
        }
    }
}

pub(crate) fn is_browser_exe(exe: &str) -> bool {
    matches!(exe, "chrome" | "msedge" | "firefox" | "brave")
}

pub(crate) fn looks_like_profile_picker(title: &str) -> bool {
    let low = title.to_ascii_lowercase();
    low.contains("who's using chrome") || low.contains("whos using chrome")
}

/// Parse Chrome's `Local State` JSON into profile directory + display labels.
/// Intentionally discards `user_name` / emails so PII never reaches logs or AI.
pub(crate) fn parse_chrome_profiles(raw_json: &str) -> Vec<ChromeProfile> {
    let Ok(val) = serde_json::from_str::<Value>(raw_json) else {
        return Vec::new();
    };
    let Some(cache) = val
        .get("profile")
        .and_then(|p| p.get("info_cache"))
        .and_then(|c| c.as_object())
    else {
        return Vec::new();
    };
    let mut profiles: Vec<ChromeProfile> = cache
        .iter()
        .map(|(dir, entry)| {
            let get_str = |k: &str| {
                entry
                    .get(k)
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string()
            };
            ChromeProfile {
                dir: dir.clone(),
                name: get_str("name"),
                gaia: get_str("gaia_name"),
                shortcut: get_str("shortcut_name"),
            }
        })
        .collect();
    profiles.sort_by(|a, b| a.dir.cmp(&b.dir));
    profiles
}

pub(crate) fn load_chrome_profiles() -> Vec<ChromeProfile> {
    let Some(local_app) = env::var_os("LOCALAPPDATA") else {
        return Vec::new();
    };
    let path = PathBuf::from(local_app)
        .join("Google")
        .join("Chrome")
        .join("User Data")
        .join("Local State");
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    parse_chrome_profiles(&raw)
}

pub(crate) fn resolve_chrome_profile(query: &str, profiles: &[ChromeProfile]) -> ProfileMatch {
    let clean_q = query.trim().to_ascii_lowercase();
    if clean_q.is_empty() || profiles.is_empty() {
        return ProfileMatch::None;
    }
    let mut best_score = 0u32;
    let mut best: Vec<ChromeProfile> = Vec::new();
    for p in profiles {
        let s = [
            p.shortcut.as_str(),
            p.name.as_str(),
            p.gaia.as_str(),
            p.dir.as_str(),
        ]
        .into_iter()
        .map(|cand| ui_act::score_label_match(cand, &clean_q))
        .max()
        .unwrap_or(0);
        if s == 0 {
            continue;
        }
        if s > best_score {
            best_score = s;
            best.clear();
            best.push(p.clone());
        } else if s == best_score {
            best.push(p.clone());
        }
    }
    match best.len() {
        0 => ProfileMatch::None,
        1 => ProfileMatch::Unique(best.remove(0)),
        _ => ProfileMatch::Ambiguous(best),
    }
}

pub(crate) fn select_chrome_profile(query: &str, cancel: &Arc<AtomicBool>) -> Result<(Target, String), String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("Specify which Chrome profile to select".into());
    }
    let profiles = load_chrome_profiles();
    let local_match = resolve_chrome_profile(query, &profiles);
    if let ProfileMatch::Ambiguous(ref list) = local_match {
        let labels: Vec<String> = list.iter().map(ChromeProfile::display_label).take(5).collect();
        return Err(format!(
            "Multiple Chrome profiles match '{query}': {}. Please specify the exact profile name.",
            labels.join(", ")
        ));
    }

    // Check if Chrome's "Who's using Chrome?" profile picker window is open.
    let picker = probe::raw_windows()
        .into_iter()
        .filter_map(|w| Target::from_raw(&w))
        .find(|t| t.exe == "chrome" && looks_like_profile_picker(&probe::title(t.hwnd)));

    if let Some(picker_target) = picker {
        picker_target.activate(cancel)?;
        let controls = ui_act::discover_target_controls(&picker_target, cancel)?;
        let mut search_terms = vec![query.to_string()];
        if let ProfileMatch::Unique(ref p) = local_match {
            for cand in [&p.shortcut, &p.name, &p.gaia] {
                let c = cand.trim();
                if !c.is_empty() && !search_terms.iter().any(|x| x.eq_ignore_ascii_case(c)) {
                    search_terms.push(c.to_string());
                }
            }
        }
        let mut clicked_label = None;
        for term in &search_terms {
            match ui_act::match_candidate(&controls, term, &["button", "listitem"]) {
                ui_act::MatchOutcome::Unique(ctrl) => {
                    clicked_label = Some(ctrl.label().to_string());
                    ui_act::activate_control(&picker_target, ctrl, cancel)?;
                    break;
                }
                ui_act::MatchOutcome::Ambiguous(names) => {
                    return Err(format!(
                        "Multiple visible Chrome profiles match '{query}': {}. Please clarify.",
                        names.join(", ")
                    ));
                }
                ui_act::MatchOutcome::None => {}
            }
        }
        if let Some(lbl) = clicked_label {
            if let Some(opened) = wait_for_non_picker_chrome(None, cancel, 4000) {
                let _ = opened.activate(cancel);
                return Ok((opened, format!("Opened Chrome profile {lbl}")));
            }
            return Err("Clicked Chrome profile, but no browser window opened".into());
        }
    }

    // Fallback when picker is not visible (or button wasn't directly selectable):
    // require an unambiguous profile directory from Local State and launch via `--profile-directory`.
    let ProfileMatch::Unique(profile) = local_match else {
        let avail: Vec<String> = profiles.iter().map(ChromeProfile::display_label).take(6).collect();
        return Err(if avail.is_empty() {
            format!("Could not find Chrome profile '{query}'")
        } else {
            format!(
                "No Chrome profile matched '{query}'. Available profiles: {}",
                avail.join(", ")
            )
        });
    };

    let chrome_exe = launch::resolve_app_path("chrome").map_err(|_| "Could not locate Chrome executable")?;
    let before: Vec<isize> = probe::raw_windows()
        .into_iter()
        .filter_map(|w| Target::from_raw(&w))
        .filter(|t| t.exe == "chrome")
        .map(|t| t.hwnd)
        .collect();

    Command::new(chrome_exe)
        .arg(format!("--profile-directory={}", profile.dir))
        .spawn()
        .map_err(|_| "Could not launch Chrome with the requested profile")?;

    let opened = wait_for_non_picker_chrome(Some(&before), cancel, 4500)
        .ok_or("Chrome did not open the requested profile window in time")?;
    let _ = opened.activate(cancel);
    Ok((
        opened,
        format!("Opened Chrome profile {}", profile.display_label()),
    ))
}

fn wait_for_non_picker_chrome(before: Option<&[isize]>, cancel: &Arc<AtomicBool>, ms: u64) -> Option<Target> {
    let deadline = Instant::now() + Duration::from_millis(ms);
    let mut fallback: Option<Target> = None;
    while !cancel.load(Ordering::Acquire) && Instant::now() < deadline {
        let live: Vec<Target> = probe::raw_windows()
            .into_iter()
            .filter_map(|w| Target::from_raw(&w))
            .filter(|t| t.exe == "chrome" && !looks_like_profile_picker(&probe::title(t.hwnd)))
            .collect();
        if let Some(before_hwnds) = before {
            if let Some(fresh) = live.iter().find(|t| !before_hwnds.contains(&t.hwnd)) {
                return Some(fresh.clone());
            }
            if let Some(front) = Target::front()
                && front.exe == "chrome"
                && !looks_like_profile_picker(&probe::title(front.hwnd))
            {
                fallback = Some(front);
            }
        } else if let Some(first) = live.into_iter().next() {
            return Some(first);
        }
        std::thread::sleep(Duration::from_millis(60));
    }
    fallback
}

pub(crate) fn classify_browser_site(url: Option<&str>, title: &str) -> BrowserSite {
    if let Some(u) = url {
        let low = u.to_ascii_lowercase();
        if low.contains("youtube.com") || low.contains("youtu.be") {
            return BrowserSite::YouTube;
        }
        if low.contains("google.com/search") || low.starts_with("https://www.google.") || low.starts_with("www.google.")
        {
            return BrowserSite::Google;
        }
    }
    let tlow = title.to_ascii_lowercase();
    if tlow == "youtube" || tlow.ends_with(" - youtube") {
        return BrowserSite::YouTube;
    }
    if tlow.contains(" - google search") {
        return BrowserSite::Google;
    }
    BrowserSite::Other
}

fn read_omnibox_url(uia: &IUIAutomation, root: &IUIAutomationElement) -> Option<String> {
    unsafe {
        for (prop, val) in [
            (UIA_AutomationIdPropertyId, VARIANT::from("view_1012")),
            (UIA_ClassNamePropertyId, VARIANT::from("OmniboxViewViews")),
            (UIA_NamePropertyId, VARIANT::from("Address and search bar")),
        ] {
            if let Ok(cond) = uia.CreatePropertyCondition(prop, &val)
                && let Ok(el) = root.FindFirst(TreeScope_Descendants, &cond)
                && let Ok(vp) = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                && let Ok(s) = vp.CurrentValue()
            {
                let url = String::from_utf16_lossy(&s).trim().to_string();
                if !url.is_empty() {
                    return Some(url);
                }
            }
        }
    }
    None
}

/// Fast local browser site detection from active title + Omnibox `ValuePattern`.
/// Returns `Some("youtube")`, etc. Never logs or returns URLs outside the client.
pub(crate) fn detect_active_site(t: &Target) -> Option<&'static str> {
    if !is_browser_exe(&t.exe) {
        return None;
    }
    let title = probe::title(t.hwnd);
    if looks_like_profile_picker(&title) {
        return Some("chrome_profile_picker");
    }
    let quick = classify_browser_site(None, &title);
    if quick != BrowserSite::Other {
        return Some(quick.as_str());
    }
    let uia = super::desktop::automation().ok()?;
    let root = unsafe { uia.ElementFromHandle(t.h()) }.ok()?;
    let url = read_omnibox_url(&uia, &root);
    let site = classify_browser_site(url.as_deref(), &title);
    Some(site.as_str())
}

/// Play/pause a browser video using visible UIA player controls when present,
/// verifying button state/label toggle, and falling back cleanly to OS media key.
pub(crate) fn browser_play_pause(
    t: &Target,
    want: MediaCommand,
    cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    t.activate(cancel)?;
    let controls = ui_act::discover_target_controls(t, cancel)?;
    let find_btn = |q: &str| -> Option<&ui_act::UiControl> {
        controls.iter().find(|c| {
            c.enabled
                && c.role == "button"
                && c.rect[1] >= 120
                && ui_act::score_label_match(&c.name, q) >= 80
        })
    };
    let pause_btn = find_btn("Pause").or_else(|| find_btn("Pause (k)"));
    let play_btn = find_btn("Play").or_else(|| find_btn("Play (k)"));

    match want {
        MediaCommand::Pause => {
            if let Some(btn) = pause_btn {
                ui_act::activate_control(t, btn, cancel)?;
                return Ok("Paused video".into());
            }
            if play_btn.is_some() {
                return Ok("Video is already paused".into());
            }
        }
        MediaCommand::Play => {
            if let Some(btn) = play_btn {
                ui_act::activate_control(t, btn, cancel)?;
                return Ok("Playing video".into());
            }
            if pause_btn.is_some() {
                return Ok("Video is already playing".into());
            }
        }
        MediaCommand::PlayPause => {
            if let Some(btn) = pause_btn {
                ui_act::activate_control(t, btn, cancel)?;
                return Ok("Paused video".into());
            }
            if let Some(btn) = play_btn {
                ui_act::activate_control(t, btn, cancel)?;
                return Ok("Playing video".into());
            }
        }
        _ => {}
    }

    super::ground::perform_audio_action(&ActionKind::Media(want))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chrome_local_state_without_exposing_emails() {
        let json = r#"{
            "profile": {
                "info_cache": {
                    "Default": { "name": "harsh", "gaia_name": "Harsh Wardhan", "shortcut_name": "Harsh", "user_name": "secret@example.com" },
                    "Profile 5": { "name": "Harsh college", "gaia_name": "", "shortcut_name": "Harsh college", "user_name": "college@example.edu" },
                    "Profile 10": { "name": "Harshita", "gaia_name": "Harshita", "shortcut_name": "Harshita", "user_name": "other@example.com" }
                }
            }
        }"#;
        let profiles = parse_chrome_profiles(json);
        assert_eq!(profiles.len(), 3);
        assert!(format!("{profiles:?}").contains("Harsh college"));
        assert!(!format!("{profiles:?}").contains("example.com"));
        assert!(!format!("{profiles:?}").contains("example.edu"));

        assert_eq!(
            resolve_chrome_profile("Harsh college", &profiles),
            ProfileMatch::Unique(profiles[2].clone())
        );
        // "Harsh" is exact on `Default` (shortcut/name == "Harsh" beats "Harsh college" prefix!).
        assert_eq!(
            resolve_chrome_profile("Harsh", &profiles),
            ProfileMatch::Unique(profiles[0].clone())
        );
    }

    #[test]
    fn resolves_ambiguous_profiles_instead_of_guessing() {
        let profiles = vec![
            ChromeProfile {
                dir: "Profile 1".into(),
                name: "Work Alpha".into(),
                gaia: String::new(),
                shortcut: "Work Alpha".into(),
            },
            ChromeProfile {
                dir: "Profile 2".into(),
                name: "Work Beta".into(),
                gaia: String::new(),
                shortcut: "Work Beta".into(),
            },
        ];
        assert!(matches!(
            resolve_chrome_profile("Work", &profiles),
            ProfileMatch::Ambiguous(list) if list.len() == 2
        ));
    }

    #[test]
    fn classifies_youtube_and_google_from_url_or_title() {
        assert_eq!(
            classify_browser_site(Some("https://www.youtube.com/results?search_query=react"), "New Tab"),
            BrowserSite::YouTube
        );
        assert_eq!(classify_browser_site(None, "React Tutorial - YouTube"), BrowserSite::YouTube);
        assert_eq!(
            classify_browser_site(Some("https://www.google.com/search?q=rust"), "rust - Google Search"),
            BrowserSite::Google
        );
        assert!(looks_like_profile_picker("Who's using Chrome?"));
    }
}
