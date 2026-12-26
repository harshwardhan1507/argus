//! Fast local Jarvis intent router (zero hardcoded screen coordinates!).
//!
//! Matches deterministic desktop commands in < 1 ms so simple actions never
//! wait 15–20 seconds for an AI reasoning round-trip. Spatial targeting and
//! post-action verification are performed separately against the real desktop
//! via `win::ground` (Win32 DWM bounds + Windows UI Automation).

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionKind {
    /// Launch an executable/protocol via Windows Shell and verify its window appears.
    Launch,
    /// Open a URL in the default browser and verify a browser window is active.
    OpenUrl,
    /// Minimize the currently focused user window.
    MinimizeActive,
    /// Maximize / restore the currently focused user window.
    MaximizeActive,
    /// Close the currently focused user window.
    CloseActive,
    SetVolume(u8),
    Mute(bool),
    Media(MediaCommand),
    Screenshot,
    SwitchWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    PlayPause,
    Next,
    Previous,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FastAction {
    /// Short label shown while locating/executing (e.g. "Opening Chrome…").
    pub label: String,
    /// Friendly subject name (e.g. "Chrome").
    pub subject: String,
    /// Execution strategy.
    pub kind: ActionKind,
    /// Executable or URL passed to Windows Shell (empty for window actions).
    pub target: String,
    /// Lowercase executable name fragments used by closed-loop window verification.
    pub verify_exes: Vec<&'static str>,
    /// Lowercase window title fragments used for verification and UIA taskbar lookup.
    pub verify_titles: Vec<&'static str>,
}

fn strip_prefix_polite(input: &str) -> String {
    let mut s = input.trim().to_string();
    loop {
        let lower = s.to_lowercase();
        let matched = [
            "hey argus,",
            "hey argus",
            "argus,",
            "argus",
            "hey jarvis,",
            "hey jarvis",
            "jarvis,",
            "jarvis",
            "hey freefall,",
            "hey freefall",
            "freefall,",
            "freefall",
            "please",
            "can you",
            "could you",
            "would you",
            "just",
        ]
        .iter()
        .find(|p| lower.starts_with(*p) && lower[p.len()..].starts_with([' ', ',', '.']))
        .copied();
        let Some(p) = matched else { break };
        s = s[p.len()..].trim_start_matches([' ', ',', '.']).to_string();
    }
    s.trim_end_matches(['.', '!', '?']).trim().to_string()
}

/// Evaluate a bounded, explicit decimal arithmetic expression entirely locally.
pub fn calculate(input: &str) -> Option<String> {
    let clean = strip_prefix_polite(input).to_ascii_lowercase();
    let expression = clean
        .strip_prefix("what is ")
        .or_else(|| clean.strip_prefix("what's "))
        .or_else(|| clean.strip_prefix("whats "))
        .or_else(|| clean.strip_prefix("calculate "))
        .or_else(|| clean.strip_prefix("compute "))
        .unwrap_or(&clean);
    if expression.len() > 128 {
        return None;
    }
    let expression = expression
        .replace(" plus ", "+")
        .replace(" minus ", "-")
        .replace(" times ", "*")
        .replace(" x ", "*")
        .replace(" multiplied by ", "*")
        .replace(" divided by ", "/")
        .replace('×', "*")
        .replace('÷', "/");
    let expression = normalize_number_words(&expression);
    let mut parser = Arithmetic {
        rest: expression.as_str(),
        operation: false,
    };
    let value = parser.sum()?;
    if !parser.operation || !parser.rest.trim().is_empty() || !value.is_finite() {
        return None;
    }
    // Keep the precision of a decimal expression without exposing stray binary digits.
    let rounded: f64 = format!("{value:.14e}").parse().ok()?;
    rounded
        .is_finite()
        .then(|| format!("{}", if rounded == 0.0 { 0.0 } else { rounded }))
}

fn normalize_number_words(input: &str) -> String {
    let words = [
        ("zero", "0"),
        ("one", "1"),
        ("two", "2"),
        ("three", "3"),
        ("four", "4"),
        ("five", "5"),
        ("six", "6"),
        ("seven", "7"),
        ("eight", "8"),
        ("nine", "9"),
        ("ten", "10"),
        ("eleven", "11"),
        ("twelve", "12"),
        ("thirteen", "13"),
        ("fourteen", "14"),
        ("fifteen", "15"),
        ("sixteen", "16"),
        ("seventeen", "17"),
        ("eighteen", "18"),
        ("nineteen", "19"),
        ("twenty", "20"),
    ];
    let mut out = String::with_capacity(input.len());
    for part in input.split_inclusive(|c: char| !c.is_ascii_alphabetic()) {
        let alpha_end = part.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(part.len());
        let word = &part[..alpha_end];
        let sep = &part[alpha_end..];
        if let Some((_, digit)) = words.iter().find(|(w, _)| *w == word) {
            out.push_str(digit);
        } else {
            out.push_str(word);
        }
        out.push_str(sep);
    }
    out
}

struct Arithmetic<'a> {
    rest: &'a str,
    operation: bool,
}

impl Arithmetic<'_> {
    fn consume(&mut self, token: char) -> bool {
        let Some(rest) = self.rest.trim_start().strip_prefix(token) else {
            return false;
        };
        self.rest = rest;
        true
    }

    fn sum(&mut self) -> Option<f64> {
        let mut result = self.product()?;
        loop {
            if self.consume('+') {
                result += self.product()?;
            } else if self.consume('-') {
                result -= self.product()?;
            } else {
                return Some(result);
            }
            self.operation = true;
        }
    }

    fn product(&mut self) -> Option<f64> {
        let mut result = self.factor()?;
        loop {
            if self.consume('*') {
                result *= self.factor()?;
            } else if self.consume('/') {
                let divisor = self.factor()?;
                if divisor == 0.0 {
                    return None;
                }
                result /= divisor;
            } else {
                return Some(result);
            }
            self.operation = true;
        }
    }

    fn factor(&mut self) -> Option<f64> {
        if self.consume('-') {
            return Some(-self.factor()?);
        }
        if self.consume('+') {
            return self.factor();
        }
        if self.consume('(') {
            let value = self.sum()?;
            return self.consume(')').then_some(value);
        }
        let text = self.rest.trim_start();
        let length = text.bytes().take_while(|b| b.is_ascii_digit() || *b == b'.').count();
        let (number, rest) = text.split_at(length);
        let value = number.parse().ok()?;
        self.rest = rest;
        Some(value)
    }
}

fn url_encode_query(q: &str) -> String {
    let mut out = String::with_capacity(q.len() * 2);
    for b in q.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Match a deterministic local command. Returns `None` for complex or ambiguous
/// requests so they route to the `agy` AI brain.
pub fn match_fast(text: &str) -> Option<FastAction> {
    let clean = strip_prefix_polite(text);
    let lower = clean.to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }

    // Refuse compound multi-step commands so they go to the AI brain.
    for word in [" and then ", " and ", " then ", " in it", " on it"] {
        if lower.contains(word) {
            return None;
        }
    }

    // Deterministic window management actions (English + Hinglish).
    match lower.as_str() {
        "minimize"
        | "minimize window"
        | "minimize this"
        | "minimize this window"
        | "window chota karo"
        | "chota karo" => {
            return Some(FastAction {
                label: "Minimizing window…".into(),
                subject: "Window".into(),
                kind: ActionKind::MinimizeActive,
                target: String::new(),
                verify_exes: vec![],
                verify_titles: vec![],
            });
        }
        "maximize"
        | "maximize window"
        | "maximize this"
        | "maximize this window"
        | "full screen"
        | "window bada karo"
        | "bada karo" => {
            return Some(FastAction {
                label: "Maximizing window…".into(),
                subject: "Window".into(),
                kind: ActionKind::MaximizeActive,
                target: String::new(),
                verify_exes: vec![],
                verify_titles: vec![],
            });
        }
        "close window"
        | "close this window"
        | "close that window"
        | "close the window"
        | "close active window"
        | "close active"
        | "close this app"
        | "close that app"
        | "close this"
        | "close that"
        | "close it"
        | "band karo"
        | "window band karo" => {
            return Some(FastAction {
                label: "Closing window…".into(),
                subject: "Window".into(),
                kind: ActionKind::CloseActive,
                target: String::new(),
                verify_exes: vec![],
                verify_titles: vec![],
            });
        }
        _ => {}
    }

    if let Some(target) = lower
        .strip_prefix("close the ")
        .or_else(|| lower.strip_prefix("close "))
    {
        let target = target.trim();
        let known = [
            ("notepad", "Notepad", vec!["notepad"], vec!["notepad"]),
            ("note pad", "Notepad", vec!["notepad"], vec!["notepad"]),
            ("chrome", "Chrome", vec!["chrome"], vec!["chrome"]),
            ("edge", "Edge", vec!["msedge"], vec!["edge"]),
            (
                "browser",
                "Browser",
                vec!["chrome", "msedge", "firefox", "brave"],
                vec![],
            ),
            (
                "calculator",
                "Calculator",
                vec!["calculatorapp", "calc"],
                vec!["calculator"],
            ),
            ("calc", "Calculator", vec!["calculatorapp", "calc"], vec!["calculator"]),
            ("explorer", "Explorer", vec!["explorer"], vec!["file explorer"]),
            ("file explorer", "Explorer", vec!["explorer"], vec!["file explorer"]),
            ("zed", "Zed", vec!["zed"], vec!["zed"]),
            ("vscode", "VS Code", vec!["code"], vec!["visual studio code"]),
            ("vs code", "VS Code", vec!["code"], vec!["visual studio code"]),
        ];
        if let Some((_, subject, verify_exes, verify_titles)) = known.iter().find(|(k, _, _, _)| *k == target) {
            return Some(FastAction {
                label: format!("Closing {subject}…"),
                subject: (*subject).into(),
                kind: ActionKind::CloseActive,
                target: String::new(),
                verify_exes: verify_exes.clone(),
                verify_titles: verify_titles.clone(),
            });
        }
    }

    let system = match lower.as_str() {
        "take a screenshot" | "take screenshot" => Some(("Taking screenshot", ActionKind::Screenshot)),
        "switch window" | "switch windows" | "previous window" => Some(("Switching windows", ActionKind::SwitchWindow)),
        "mute" | "mute volume" | "mute system volume" => Some(("Muting volume", ActionKind::Mute(true))),
        "unmute" | "unmute volume" | "unmute system volume" => Some(("Unmuting volume", ActionKind::Mute(false))),
        "play or pause media" | "toggle media playback" => {
            Some(("Toggling playback", ActionKind::Media(MediaCommand::PlayPause)))
        }
        "next track" | "next song" => Some(("Skipping to the next track", ActionKind::Media(MediaCommand::Next))),
        "previous track" | "previous song" => {
            Some(("Going to the previous track", ActionKind::Media(MediaCommand::Previous)))
        }
        _ => lower
            .strip_prefix("set volume to ")
            .or_else(|| lower.strip_prefix("set system volume to "))
            .and_then(|value| {
                value
                    .trim_end_matches('%')
                    .trim_end_matches(" percent")
                    .trim()
                    .parse::<u8>()
                    .ok()
            })
            .filter(|&percent| percent <= 100)
            .map(|percent| ("Setting volume", ActionKind::SetVolume(percent))),
    };
    if let Some((label, kind)) = system {
        return Some(FastAction {
            label: label.into(),
            subject: "System audio".into(),
            kind,
            target: String::new(),
            verify_exes: vec![],
            verify_titles: vec![],
        });
    }

    if let Some(query) = lower
        .strip_prefix("search files for ")
        .or_else(|| lower.strip_prefix("find files named "))
    {
        let query = clean[lower.len() - query.len()..].trim();
        if !query.is_empty() {
            return Some(FastAction {
                label: "Searching files…".into(),
                subject: "File Explorer search".into(),
                kind: ActionKind::OpenUrl,
                target: format!("search-ms:query={}", url_encode_query(query).replace('+', "%20")),
                verify_exes: vec!["explorer"],
                verify_titles: vec!["search results"],
            });
        }
    }

    // Web searches: English ("search <q>", "google <q>") + Hinglish ("<q> search karo").
    if let Some(q) = lower
        .strip_prefix("search youtube for ")
        .or_else(|| lower.strip_prefix("search on youtube "))
    {
        let q = clean[lower.len() - q.len()..].trim();
        if !q.is_empty() {
            return Some(FastAction {
                label: format!("Searching YouTube: {q}"),
                subject: "YouTube".into(),
                kind: ActionKind::OpenUrl,
                target: format!("https://www.youtube.com/results?search_query={}", url_encode_query(q)),
                verify_exes: vec!["chrome", "msedge", "firefox", "brave"],
                verify_titles: vec!["youtube"],
            });
        }
    }
    if let Some(q) = lower
        .strip_prefix("youtube pe ")
        .and_then(|s| s.strip_suffix(" search karo").or_else(|| s.strip_suffix(" chalao")))
    {
        let q = q.trim();
        if !q.is_empty() {
            return Some(FastAction {
                label: format!("Searching YouTube: {q}"),
                subject: "YouTube".into(),
                kind: ActionKind::OpenUrl,
                target: format!("https://www.youtube.com/results?search_query={}", url_encode_query(q)),
                verify_exes: vec!["chrome", "msedge", "firefox", "brave"],
                verify_titles: vec!["youtube"],
            });
        }
    }
    if let Some(q) = lower
        .strip_prefix("google pe ")
        .and_then(|s| s.strip_suffix(" search karo"))
    {
        let q = q.trim();
        if !q.is_empty() {
            return Some(FastAction {
                label: format!("Searching: {q}"),
                subject: "Browser".into(),
                kind: ActionKind::OpenUrl,
                target: format!("https://www.google.com/search?q={}", url_encode_query(q)),
                verify_exes: vec!["chrome", "msedge", "firefox", "brave"],
                verify_titles: vec!["google"],
            });
        }
    }
    if let Some(q) = lower
        .strip_prefix("search for ")
        .or_else(|| lower.strip_prefix("google "))
        .or_else(|| lower.strip_prefix("search "))
    {
        let q = clean[lower.len() - q.len()..].trim();
        if !q.is_empty() {
            return Some(FastAction {
                label: format!("Searching: {q}"),
                subject: "Browser".into(),
                kind: ActionKind::OpenUrl,
                target: format!("https://www.google.com/search?q={}", url_encode_query(q)),
                verify_exes: vec!["chrome", "msedge", "firefox", "brave"],
                verify_titles: vec!["google"],
            });
        }
    }

    // App / Website launch: English prefixes ("open <x>") or Hinglish suffixes ("<x> kholo / open karo / chalao").
    let name = if let Some(prefix) = ["open the ", "open ", "launch the ", "launch ", "start the ", "start "]
        .into_iter()
        .find(|prefix| lower.starts_with(prefix))
    {
        &clean[prefix.len()..]
    } else {
        let suffix = [" khol do", " kholo", " open karo", " chalao"]
            .into_iter()
            .find(|suffix| lower.ends_with(suffix))?;
        &clean[..clean.len() - suffix.len()]
    };
    let mut name = name.trim();
    for suffix in [" please", " for me"] {
        if name.to_ascii_lowercase().ends_with(suffix) {
            name = name[..name.len() - suffix.len()].trim_end_matches([',', ' ']);
        }
    }
    let name = name
        .strip_prefix('"')
        .and_then(|name| name.strip_suffix('"'))
        .unwrap_or(name);
    if let Some(action) = known_open(&name.to_ascii_lowercase()) {
        return Some(action);
    }
    if !is_open_candidate(name) {
        return None;
    }
    Some(FastAction {
        label: format!("Opening {name}…"),
        subject: name.into(),
        kind: ActionKind::Launch,
        target: name.into(),
        verify_exes: vec![],
        verify_titles: vec![],
    })
}

fn known_open(name: &str) -> Option<FastAction> {
    let (subject, kind, target, exes, titles): (&str, ActionKind, &str, Vec<&'static str>, Vec<&'static str>) =
        match name {
            "chrome" | "google chrome" | "chrome browser" | "browser" => {
                ("Chrome", ActionKind::Launch, "chrome", vec!["chrome"], vec!["chrome"])
            }
            "edge" | "microsoft edge" => ("Edge", ActionKind::Launch, "msedge", vec!["msedge"], vec!["edge"]),
            "firefox" => (
                "Firefox",
                ActionKind::Launch,
                "firefox",
                vec!["firefox"],
                vec!["firefox"],
            ),
            "youtube" => (
                "YouTube",
                ActionKind::OpenUrl,
                "https://www.youtube.com",
                vec!["chrome", "msedge", "firefox", "brave"],
                vec!["youtube"],
            ),
            "google" => (
                "Google",
                ActionKind::OpenUrl,
                "https://www.google.com",
                vec!["chrome", "msedge", "firefox", "brave"],
                vec!["google"],
            ),
            "github" => (
                "GitHub",
                ActionKind::OpenUrl,
                "https://github.com",
                vec!["chrome", "msedge", "firefox", "brave"],
                vec!["github"],
            ),
            "gmail" | "mail" | "email" => (
                "Gmail",
                ActionKind::OpenUrl,
                "https://mail.google.com",
                vec!["chrome", "msedge", "firefox", "brave"],
                vec!["gmail", "mail"],
            ),
            "chatgpt" => (
                "ChatGPT",
                ActionKind::OpenUrl,
                "https://chatgpt.com",
                vec!["chrome", "msedge", "firefox", "brave"],
                vec!["chatgpt"],
            ),
            "reddit" => (
                "Reddit",
                ActionKind::OpenUrl,
                "https://www.reddit.com",
                vec!["chrome", "msedge", "firefox", "brave"],
                vec!["reddit"],
            ),
            "notepad" | "note pad" => (
                "Notepad",
                ActionKind::Launch,
                "notepad",
                vec!["notepad"],
                vec!["notepad"],
            ),
            "calculator" | "calc" => (
                "Calculator",
                ActionKind::Launch,
                "calc",
                vec!["calculatorapp", "calc"],
                vec!["calculator"],
            ),
            "explorer" | "file explorer" | "files" | "my computer" => (
                "Explorer",
                ActionKind::Launch,
                "explorer",
                vec!["explorer"],
                vec!["file explorer", "home", "desktop"],
            ),
            "sound settings" => (
                "Sound settings",
                ActionKind::Launch,
                "ms-settings:sound",
                vec!["systemsettings"],
                vec!["settings", "sound"],
            ),
            "bluetooth settings" => (
                "Bluetooth settings",
                ActionKind::Launch,
                "ms-settings:bluetooth",
                vec!["systemsettings"],
                vec!["settings", "bluetooth"],
            ),
            "settings" | "windows settings" => (
                "Settings",
                ActionKind::Launch,
                "ms-settings:",
                vec!["systemsettings"],
                vec!["settings"],
            ),
            "terminal" | "windows terminal" => (
                "Terminal",
                ActionKind::Launch,
                "wt",
                vec!["windowsterminal"],
                vec!["terminal", "powershell"],
            ),
            "cmd" | "command prompt" => (
                "Command Prompt",
                ActionKind::Launch,
                "cmd",
                vec!["cmd", "windowsterminal"],
                vec!["command prompt"],
            ),
            "powershell" => (
                "PowerShell",
                ActionKind::Launch,
                "powershell",
                vec!["powershell", "windowsterminal"],
                vec!["powershell"],
            ),
            "task manager" => (
                "Task Manager",
                ActionKind::Launch,
                "taskmgr",
                vec!["taskmgr"],
                vec!["task manager"],
            ),
            "paint" => ("Paint", ActionKind::Launch, "mspaint", vec!["mspaint"], vec!["paint"]),
            "spotify" => (
                "Spotify",
                ActionKind::Launch,
                "spotify:",
                vec!["spotify"],
                vec!["spotify"],
            ),
            "vscode" | "vs code" | "code" | "visual studio code" => (
                "VS Code",
                ActionKind::Launch,
                "code",
                vec!["code"],
                vec!["visual studio code"],
            ),
            "discord" => (
                "Discord",
                ActionKind::Launch,
                "discord:",
                vec!["discord"],
                vec!["discord"],
            ),
            "whatsapp" => (
                "WhatsApp",
                ActionKind::Launch,
                "whatsapp:",
                vec!["whatsapp"],
                vec!["whatsapp"],
            ),
            _ => return None,
        };

    Some(FastAction {
        label: format!("Opening {subject}…"),
        subject: subject.into(),
        kind,
        target: target.into(),
        verify_exes: exes,
        verify_titles: titles,
    })
}

pub(crate) fn is_open_candidate(name: &str) -> bool {
    if name.is_empty() || name.len() > 2_048 || name.chars().any(char::is_control) {
        return false;
    }
    if let [drive, b':', b'\\' | b'/', rest @ ..] = name.as_bytes()
        && drive.is_ascii_alphabetic()
    {
        return !rest
            .iter()
            .any(|b| matches!(b, b':' | b'"' | b'<' | b'>' | b'|' | b'*' | b'?'));
    }
    name.chars().any(char::is_alphanumeric)
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_' | '+' | '(' | ')'))
}

#[cfg(windows)]
pub fn launch(action: &FastAction, is_cancelled: impl Fn() -> bool) -> Result<(), String> {
    crate::win::launch::open_local(action, is_cancelled)
}

#[cfg(windows)]
pub(crate) fn planner_open_alias(name: &str) -> Option<FastAction> {
    known_open(&name.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_only_explicit_local_arithmetic() {
        assert_eq!(calculate("2 + 2").as_deref(), Some("4"));
        assert_eq!(
            calculate("Hey ARGUS, what is 7 plus 6 / (2 - 4)?").as_deref(),
            Some("4")
        );
        assert_eq!(calculate("calculate 0.1 plus 0.2").as_deref(), Some("0.3"));
        assert_eq!(calculate("calculate -(2.5 × 2)").as_deref(), Some("-5"));
        for rejected in ["tell me 2 + 2", "7 / 0", "1 + (3", "3+4 hello", "2", "2; 4", "1e2+3"] {
            assert!(calculate(rejected).is_none(), "{rejected}");
        }
    }

    #[test]
    fn matches_literal_local_names_and_paths_without_parsing_shell_syntax() {
        let action = match_fast(r#"Open "C:\Users\Example\Notes & Plans\ÄÖ.txt""#).unwrap();
        assert_eq!(action.target, r"C:\Users\Example\Notes & Plans\ÄÖ.txt");
        assert!(action.verify_titles.is_empty());
        assert_eq!(match_fast("Open Zed").unwrap().target, "Zed");
        for rejected in [
            r"open \\remote\share",
            "open cmd /c whoami",
            "open ms-settings:network",
            "open foo | bar",
        ] {
            assert!(match_fast(rejected).is_none(), "{rejected}");
        }
    }

    #[test]
    fn matches_common_jarvis_commands_without_hardcoded_coords() {
        let chrome = match_fast("open chrome").unwrap();
        assert_eq!(chrome.target, "chrome");
        assert_eq!(
            match_fast("Can you open Google Chrome for me?").unwrap().target,
            "chrome"
        );
        assert_eq!(chrome.verify_exes, vec!["chrome"]);
        assert_eq!(
            match_fast("Hey Jarvis, open the Chrome browser!").unwrap().target,
            "chrome"
        );
        assert_eq!(
            match_fast("please open youtube").unwrap().target,
            "https://www.youtube.com"
        );
        assert_eq!(match_fast("launch calculator").unwrap().target, "calc");
        assert_eq!(
            match_fast("search rust lang").unwrap().target,
            "https://www.google.com/search?q=rust+lang"
        );
        assert_eq!(match_fast("minimize window").unwrap().kind, ActionKind::MinimizeActive);
        assert_eq!(match_fast("maximize").unwrap().kind, ActionKind::MaximizeActive);
        assert_eq!(match_fast("close this window").unwrap().kind, ActionKind::CloseActive);
        assert_eq!(match_fast("close notepad").unwrap().kind, ActionKind::CloseActive);
        assert_eq!(match_fast("close the notepad").unwrap().subject, "Notepad");
        assert_eq!(match_fast("close chrome").unwrap().subject, "Chrome");
        assert_eq!(match_fast("chrome kholo").unwrap().target, "chrome");
        assert_eq!(
            match_fast("youtube open karo").unwrap().target,
            "https://www.youtube.com"
        );
        assert_eq!(match_fast("notepad khol do").unwrap().target, "notepad");
        assert_eq!(
            match_fast("window chota karo").unwrap().kind,
            ActionKind::MinimizeActive
        );
        assert_eq!(
            match_fast("youtube pe lofi music search karo").unwrap().target,
            "https://www.youtube.com/results?search_query=lofi+music"
        );
        assert!(match_fast("open chrome and search for cats").is_none());
        assert!(match_fast("explain quantum physics").is_none());
    }
}
