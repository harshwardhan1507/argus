//! Fast local Jarvis intent router (zero hardcoded screen coordinates!).
//!
//! Matches deterministic desktop commands in < 1 ms so simple actions never
//! wait 15–20 seconds for an AI reasoning round-trip. Spatial targeting and
//! post-action verification are performed separately against the real desktop
//! via `win::ground` (Win32 DWM bounds + Windows UI Automation).

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UiControlOp {
    ClickNamed(String),
    SelectNamed(String),
    FocusField(String),
    TypeInField { field: String, text: String },
    ClickOrdinal { ordinal: usize, kind_hint: String },
    ReadResult,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionKind {
    /// Launch an executable/protocol via Windows Shell and verify its window appears.
    Launch,
    /// Open a URL in the default browser and verify a browser window is active.
    OpenUrl,
    SearchFiles {
        all_drives: bool,
    },
    /// Minimize the currently focused user window.
    MinimizeActive,
    /// Maximize / restore the currently focused user window.
    MaximizeActive,
    RestoreActive,
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
    RestoreTab,
    BrowserBack,
    BrowserForward,
    BrowserRefresh,
    ScrollUp,
    ScrollDown,
    ScrollMore,
    EditShortcut(EditCommand),
    Write,
    /// Drive Windows Calculator buttons via UIA and read back `#CalculatorResults`.
    CalculatorInput,
    /// Generic local UIA control interaction (click/select/focus/type/ordinal/read).
    UiControl(UiControlOp),
    /// Select or launch a specific Google Chrome profile cleanly without AI/email leaks.
    SelectChromeProfile,
    /// Close the currently focused user window.
    CloseActive,
    SetVolume(u8),
    AdjustVolume(i8),
    Mute(bool),
    Media(MediaCommand),
    Screenshot,
    SwitchWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCommand {
    PlayPause,
    Play,
    Pause,
    Next,
    Previous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditCommand {
    SelectAll,
    Copy,
    Paste,
    Cut,
    Undo,
    Redo,
    NewLine,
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
    let normalized = input
        .replace('\u{2581}', " ")
        .replace(['\u{2018}', '\u{2019}'], "'")
        .replace(['\u{201C}', '\u{201D}'], "\"");
    let mut s = normalized.split_whitespace().collect::<Vec<_>>().join(" ");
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
            "okay",
            "ok",
            "hey",
            "now",
            "um",
            "uh",
            "so",
            "well",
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
    s.trim_matches(|c: char| matches!(c, ' ' | ',' | '.' | '!' | '?' | ';' | ':'))
        .to_string()
}

/// Evaluate a bounded, explicit decimal arithmetic expression entirely locally.
pub fn calculate(input: &str) -> Option<String> {
    arithmetic(input, false).flatten()
}

/// Only speech recognizers need homophones. Keep this normalization local
/// to complete expressions, never general prose, filenames or typed text.
pub fn arithmetic_reply(input: &str, spoken: bool) -> Option<String> {
    if incomplete_division(input) {
        return Some("Which numbers should I divide?".into());
    }
    Some(match arithmetic(input, spoken)? {
        Some(value) => format!("The answer is {value}."),
        None => "I can't divide by zero.".into(),
    })
}

/// The outer option distinguishes non-math from a valid, undefined result.
fn arithmetic(input: &str, spoken: bool) -> Option<Option<String>> {
    let (expression, _) = parse_arithmetic_tokens(input, spoken)?;
    let mut parser = Arithmetic {
        rest: expression.as_str(),
        operation: false,
        division_by_zero: false,
    };
    let value = parser.sum()?;
    if !parser.operation || !parser.rest.trim().is_empty() {
        return None;
    }
    if parser.division_by_zero {
        return Some(None);
    }
    // Keep the precision of a decimal expression without exposing stray binary digits.
    let rounded: f64 = format!("{value:.14e}").parse().ok()?;
    rounded
        .is_finite()
        .then(|| Some(format!("{}", if rounded == 0.0 { 0.0 } else { rounded })))
}

fn parse_arithmetic_tokens(input: &str, spoken: bool) -> Option<(String, bool)> {
    let mut clean = strip_prefix_polite(input).to_ascii_lowercase().replace('’', "'");
    clean = clean.trim_start_matches(['.', ',', ' ']).to_string();
    let mut explicit_calc = false;
    if let Some(rest) = clean
        .strip_prefix("using the actual calculator ")
        .or_else(|| clean.strip_prefix("using the calculator "))
        .or_else(|| clean.strip_prefix("using calculator "))
        .or_else(|| clean.strip_prefix("use calculator to "))
        .or_else(|| clean.strip_prefix("in calculator "))
        .or_else(|| clean.strip_prefix("on calculator "))
    {
        clean = rest.trim().to_string();
        explicit_calc = true;
    }
    for sfx in [
        " using the actual calculator ui",
        " using the calculator ui",
        " using calculator ui",
        " on the calculator app",
        " in the calculator app",
        " using the actual calculator",
        " using the calculator",
        " using calculator",
        " on the calculator",
        " in the calculator",
        " in calculator",
        " on calculator",
    ] {
        if let Some(stem) = clean.strip_suffix(sfx) {
            clean = stem.trim().to_string();
            explicit_calc = true;
            break;
        }
    }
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
        .replace(" plus ", " + ")
        .replace(" minus ", " - ")
        .replace(" times ", " * ")
        .replace(" x ", " * ")
        .replace(" multiplied by ", " * ")
        .replace(" divided by ", " / ")
        .replace('×', " * ")
        .replace('÷', " / ");
    Some((normalize_number_words(&expression, spoken), explicit_calc))
}

/// Extract a Calculator-UI button sequence (`"25*8"`) when the utterance
/// requests an arithmetic operation either explicitly in Calculator or while
/// Calculator is the active/targeted window.
pub fn calculator_expression(input: &str, active_exe: Option<&str>) -> Option<String> {
    let (expression, explicit_calc) = parse_arithmetic_tokens(input, true)?;
    let on_calc = matches!(active_exe, Some("calculatorapp" | "calc"));
    if !explicit_calc && !on_calc {
        return None;
    }
    let mut parser = Arithmetic {
        rest: expression.as_str(),
        operation: false,
        division_by_zero: false,
    };
    let _ = parser.sum()?;
    if !parser.operation || parser.division_by_zero || !parser.rest.trim().is_empty() {
        return None;
    }
    let compact: String = expression.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.is_empty()
        || compact.len() > 64
        || !compact
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '.' | '+' | '-' | '*' | '/'))
    {
        return None;
    }
    Some(compact)
}

fn normalize_number_words(input: &str, spoken: bool) -> String {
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
        ("thirty", "30"),
        ("forty", "40"),
        ("fifty", "50"),
        ("sixty", "60"),
        ("seventy", "70"),
        ("eighty", "80"),
        ("ninety", "90"),
    ];
    let tens_val = |w: &str| -> Option<u32> {
        match w {
            "twenty" => Some(20),
            "thirty" => Some(30),
            "forty" => Some(40),
            "fifty" => Some(50),
            "sixty" => Some(60),
            "seventy" => Some(70),
            "eighty" => Some(80),
            "ninety" => Some(90),
            _ => None,
        }
    };
    let unit_val = |w: &str| -> Option<u32> {
        match w {
            "one" => Some(1),
            "two" => Some(2),
            "three" => Some(3),
            "four" => Some(4),
            "five" => Some(5),
            "six" => Some(6),
            "seven" => Some(7),
            "eight" => Some(8),
            "nine" => Some(9),
            _ => None,
        }
    };
    let parts: Vec<&str> = input.split_inclusive(|c: char| !c.is_ascii_alphabetic()).collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < parts.len() {
        let part = parts[i];
        let alpha_end = part.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(part.len());
        let raw_word = &part[..alpha_end];
        let word = match raw_word {
            "too" | "to" if spoken => "two",
            "won" if spoken => "one",
            "for" if spoken => "four",
            "ate" if spoken => "eight",
            other => other,
        };
        let sep = &part[alpha_end..];
        if let Some(t) = tens_val(word)
            && matches!(sep, " " | "-")
            && let Some(next_part) = parts.get(i + 1)
        {
            let na = next_part.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(next_part.len());
            let nw = match &next_part[..na] {
                "too" | "to" if spoken => "two",
                "won" if spoken => "one",
                "for" if spoken => "four",
                "ate" if spoken => "eight",
                other => other,
            };
            if let Some(u) = unit_val(nw) {
                out.push_str(&(t + u).to_string());
                out.push_str(&next_part[na..]);
                i += 2;
                continue;
            }
        }
        if let Some((_, digit)) = words.iter().find(|(w, _)| *w == word) {
            out.push_str(digit);
        } else {
            out.push_str(word);
        }
        out.push_str(sep);
        i += 1;
    }
    out
}

struct Arithmetic<'a> {
    rest: &'a str,
    operation: bool,
    division_by_zero: bool,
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
                    self.division_by_zero = true;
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListeningCommand {
    Listen,
    Sleep,
    EndSession,
    CancelTask,
    Stop,
    Silence,
}

/// Lifecycle controls take precedence over the command queue and app launches.
pub fn listening_command(input: &str) -> Option<ListeningCommand> {
    use ListeningCommand::*;
    match strip_prefix_polite(input).to_ascii_lowercase().as_str() {
        "start listening" | "wake up" | "wake up argus" | "hey argus" => Some(Listen),
        "stop listening" | "go to sleep" | "sleep" => Some(Sleep),
        "end session" | "stop session" | "close session" | "goodbye" | "bye argus" | "bye" => Some(EndSession),
        "cancel current task" | "cancel task" | "never mind" | "nevermind" => Some(CancelTask),
        "stop" | "stop stop" | "cancel" | "stop please" => Some(Stop),
        "stop speaking" | "stop talking" | "be quiet" => Some(Silence),
        _ => None,
    }
}

pub fn literal_needs_approval(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| {
        matches!(
            word,
            "send"
                | "submit"
                | "delete"
                | "remove"
                | "purchase"
                | "buy"
                | "pay"
                | "login"
                | "password"
                | "passcode"
                | "credential"
                | "credentials"
                | "secret"
                | "token"
                | "pin"
                | "otp"
        )
    }) || ["log in", "sign in", "api key", "credit card"]
        .iter()
        .any(|term| text.contains(term))
}

/// Detect high-confidence literal secret prefixes (not ordinary English words).
/// Used so drafting prose like "write an article about passwords" in Notepad
/// never triggers a false confirmation, while pasting an actual API token still asks.
pub fn looks_like_secret_literal(text: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "sk-",
        "sk_live_",
        "sk_test_",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "akia",
        "aiza",
        "xoxb-",
        "xoxp-",
        "nvapi-",
        "gsk_",
    ];
    text.split_whitespace().any(|tok| {
        let trimmed = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | '.' | ';' | ':' | '(' | ')'));
        if trimmed.len() < 20 {
            return false;
        }
        let lower = trimmed.to_ascii_lowercase();
        PREFIXES.iter().any(|p| lower.starts_with(p))
    })
}

/// Context-aware approval check for literal text insertion.
/// Ordinary prose typed into a verified non-password Notepad document cannot
/// send messages, delete files, or submit credentials, so keyword-based checks
/// only apply to non-Notepad/unknown targets.
pub fn literal_needs_approval_for_target(exe: &str, text: &str) -> bool {
    if exe.eq_ignore_ascii_case("notepad") {
        return looks_like_secret_literal(text);
    }
    literal_needs_approval(text)
}

pub fn incomplete_division(input: &str) -> bool {
    let text = strip_prefix_polite(input).to_ascii_lowercase();
    text == "divided by" || text.ends_with(" divided by") || text.starts_with("divided by ")
}

fn local(label: &str, kind: ActionKind) -> FastAction {
    FastAction {
        label: label.into(),
        subject: "Window".into(),
        kind,
        target: String::new(),
        verify_exes: Vec::new(),
        verify_titles: Vec::new(),
    }
}

/// Both English speech packs can transcribe "write" as "right". Resolve
/// this only for a spoken sequence of individual digits in a selected
/// Notepad session. Never interpret ordinary directions as typing.
pub fn spoken_digits(text: &str) -> Option<FastAction> {
    if text.len() > 180 || text.chars().any(char::is_control) {
        return None;
    }
    let clean = strip_prefix_polite(text).to_ascii_lowercase();
    let (verb, literal) = clean.split_once(' ')?;
    if !matches!(verb, "write" | "right" | "type") {
        return None;
    }
    let mapped = normalize_number_words(&literal.replace(',', " "), false);
    let digits = mapped.split_whitespace().collect::<Vec<_>>();
    if !(3..=20).contains(&digits.len()) || !digits.iter().all(|s| s.len() == 1 && s.as_bytes()[0].is_ascii_digit()) {
        return None;
    }
    match_fast(&format!("write {}", digits.join(" ")))
}

/// Match a deterministic local command. Ambiguous requests use the planner.
pub fn match_fast(text: &str) -> Option<FastAction> {
    match_fast_with_app(text, None)
}

/// Match a deterministic local command with active-application context so
/// Notepad dictation homophones and Calculator UI interactions stay scoped.
pub fn match_fast_with_app(text: &str, active_exe: Option<&str>) -> Option<FastAction> {
    match_fast_with_context(text, active_exe, None)
}

/// Match a deterministic local command with both active executable and
/// active browser site context (e.g. `"youtube"`).
pub fn match_fast_with_context(text: &str, active_exe: Option<&str>, active_site: Option<&str>) -> Option<FastAction> {
    if let Some(expr) = calculator_expression(text, active_exe) {
        return Some(FastAction {
            label: "Calculating in Calculator…".into(),
            subject: "Calculator".into(),
            kind: ActionKind::CalculatorInput,
            target: expr,
            verify_exes: vec!["calculatorapp", "calc"],
            verify_titles: vec!["calculator"],
        });
    }
    match_fast_core_with_site(text, active_site)
        .or_else(|| rewrite_right_as_write(text, active_exe).and_then(|s| match_fast_core_with_site(&s, active_site)))
}

/// Return true when a partial streaming transcript already forms a complete,
/// closed local command that should not wait for a long tail silence.
pub fn is_fast_complete_partial(text: &str) -> bool {
    let clean = strip_prefix_polite(text);
    let lower = clean.to_ascii_lowercase();
    if lower.is_empty() || lower.ends_with(" and") || lower.ends_with(" or") || lower.ends_with(" then") {
        return false;
    }
    if lower.starts_with("open ") || lower.starts_with("launch ") || lower.starts_with("start ") {
        return false;
    }
    let Some(action) = match_fast(&clean) else {
        return false;
    };
    matches!(
        action.kind,
        ActionKind::MinimizeActive
            | ActionKind::MaximizeActive
            | ActionKind::RestoreActive
            | ActionKind::NewTab
            | ActionKind::CloseTab
            | ActionKind::NextTab
            | ActionKind::PrevTab
            | ActionKind::RestoreTab
            | ActionKind::BrowserBack
            | ActionKind::BrowserForward
            | ActionKind::BrowserRefresh
            | ActionKind::ScrollUp
            | ActionKind::ScrollDown
            | ActionKind::ScrollMore
            | ActionKind::EditShortcut(_)
            | ActionKind::CloseActive
            | ActionKind::SetVolume(_)
            | ActionKind::AdjustVolume(_)
            | ActionKind::Mute(_)
            | ActionKind::Media(_)
            | ActionKind::Screenshot
            | ActionKind::SwitchWindow
    )
}

fn rewrite_right_as_write(text: &str, active_exe: Option<&str>) -> Option<String> {
    if text.chars().any(char::is_control) {
        return None;
    }
    let clean = strip_prefix_polite(text);
    let lower = clean.to_ascii_lowercase();
    if !lower.starts_with("right ") || lower.len() > 600 {
        return None;
    }
    let raw_rest = clean.get(6..)?.trim();
    if raw_rest.is_empty() {
        return None;
    }
    let rest_lower = raw_rest.trim_end_matches(['.', '!', '?', ',']).to_ascii_lowercase();
    let explicit_notepad = [
        " in notepad",
        " on notepad",
        " into notepad",
        " into the notepad",
        " inside notepad",
        " inside the notepad",
    ]
    .iter()
    .any(|sfx| rest_lower.ends_with(sfx));
    if !explicit_notepad && active_exe != Some("notepad") {
        return None;
    }
    let first_word = rest_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or("");
    let blocked_heads = [
        "click", "now", "here", "there", "side", "arrow", "turn", "back", "shift", "ctrl", "control",
        "alt", "win", "align", "margin", "tab", "window", "scroll", "up", "down", "left", "right",
        "corner", "edge",
    ];
    if !explicit_notepad && blocked_heads.contains(&first_word) {
        return None;
    }
    Some(format!("write {raw_rest}"))
}

fn match_fast_core_with_site(text: &str, active_site: Option<&str>) -> Option<FastAction> {
    let clean = strip_prefix_polite(text);
    let lower = clean.to_ascii_lowercase();
    if lower.is_empty() || listening_command(&clean).is_some() {
        return None;
    }

    // Refuse compound multi-step commands so they go to the AI brain.
    for word in [" and then ", " and ", " then ", " in it", " on it"] {
        if lower.contains(word) {
            return None;
        }
    }

    // Only a literal, single-line insertion in an identified Notepad editor.
    // Never interpret text as shell input, shortcuts, or an instruction to submit.
    if let Some(prefix) = ["write ", "type "].into_iter().find(|p| lower.starts_with(p))
        && clean.len() <= 600
        && !text.chars().any(char::is_control)
        && !["write a ", "write an ", "write me ", "write about ", "write code "]
            .iter()
            .any(|p| lower.starts_with(p))
    {
        let literal = text.trim();
        let raw_rest = literal
            .find(&clean)
            .and_then(|idx| literal.get(idx + prefix.len()..))
            .or_else(|| clean.get(prefix.len()..))?
            .trim();
        let rest_lower = raw_rest.trim_end_matches(['.', '!', '?']).to_ascii_lowercase();
        // Allow explicit "in notepad" / "on notepad" / "into the notepad" suffixes (e.g. "write 1 2 3 4 5 6 in notepad").
        let stripped = [
            " inside the notepad",
            " inside notepad",
            " in the notepad",
            " into the notepad",
            " on the notepad",
            " in notepad",
            " into notepad",
            " on notepad",
            " in the note pad",
            " on the note pad",
            " in note pad",
            " on note pad",
            " in node pad",
            " on node pad",
        ]
        .iter()
        .find_map(|sfx| {
            let body = rest_lower.strip_suffix(sfx)?;
            let trimmed_end = body.len();
            raw_rest.get(..trimmed_end).map(|s| s.trim_end_matches([',', ' ']))
        });
        let target_text = match stripped {
            Some(body) => body,
            None if !lower.contains(" in ") && !lower.contains(" into ") => raw_rest,
            None => return None,
        };
        let target_text = target_text
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(target_text)
            .trim();
        if !target_text.is_empty() {
            let mut action = local("Writing in Notepad…", ActionKind::Write);
            action.target = target_text.to_owned();
            action.subject = "Notepad".into();
            action.verify_exes = vec!["notepad"];
            return Some(action);
        }
    }

    // Deterministic window, tab, browser navigation, and editing actions (English + Hinglish).
    match lower.as_str() {
        "restore"
        | "restore window"
        | "restore the window"
        | "restore this window"
        | "restore this"
        | "unmaximize"
        | "unminimize" => {
            return Some(local("Restoring window…", ActionKind::RestoreActive));
        }
        "new tab" | "open new tab" | "open a new tab" | "create a new tab" | "create new tab" | "add a tab"
        | "add a new tab" | "add new tab" => {
            return Some(local("Opening tab…", ActionKind::NewTab));
        }
        "close tab" | "close the tab" | "close this tab" | "close current tab" | "close the current tab" => {
            return Some(local("Closing tab…", ActionKind::CloseTab));
        }
        "next tab" | "switch to next tab" | "go to next tab" => {
            return Some(local("Switching to next tab…", ActionKind::NextTab));
        }
        "previous tab" | "prev tab" | "switch to previous tab" | "go to previous tab" | "last tab" => {
            return Some(local("Switching to previous tab…", ActionKind::PrevTab));
        }
        "restore tab"
        | "reopen tab"
        | "reopen closed tab"
        | "reopen the closed tab"
        | "restore closed tab"
        | "undo close tab" => {
            return Some(local("Restoring closed tab…", ActionKind::RestoreTab));
        }
        "go back" | "navigate back" | "back" | "previous page" => {
            return Some(local("Going back…", ActionKind::BrowserBack));
        }
        "go forward" | "navigate forward" | "forward" | "next page" => {
            return Some(local("Going forward…", ActionKind::BrowserForward));
        }
        "refresh" | "refresh page" | "refresh the page" | "reload" | "reload page" | "reload the page" => {
            return Some(local("Refreshing page…", ActionKind::BrowserRefresh));
        }
        "scroll down" | "page down" => {
            return Some(local("Scrolling down…", ActionKind::ScrollDown));
        }
        "scroll up" | "page up" => {
            return Some(local("Scrolling up…", ActionKind::ScrollUp));
        }
        "a little more"
        | "scroll a little more"
        | "scroll more"
        | "a bit more"
        | "scroll a bit more"
        | "keep scrolling" => {
            return Some(local("Scrolling more…", ActionKind::ScrollMore));
        }
        "select all" | "select everything" => {
            return Some(local(
                "Selecting all…",
                ActionKind::EditShortcut(EditCommand::SelectAll),
            ));
        }
        "copy" | "copy that" | "copy this" | "copy selection" => {
            return Some(local("Copying…", ActionKind::EditShortcut(EditCommand::Copy)));
        }
        "paste" | "paste here" | "paste it" | "paste that" => {
            return Some(local("Pasting…", ActionKind::EditShortcut(EditCommand::Paste)));
        }
        "cut" | "cut that" | "cut this" | "cut selection" => {
            return Some(local("Cutting…", ActionKind::EditShortcut(EditCommand::Cut)));
        }
        "undo" | "undo that" => {
            return Some(local("Undoing…", ActionKind::EditShortcut(EditCommand::Undo)));
        }
        "redo" | "redo that" => {
            return Some(local("Redoing…", ActionKind::EditShortcut(EditCommand::Redo)));
        }
        "new line" | "insert new line" | "newline" | "press enter" | "hit enter" => {
            return Some(local(
                "Inserting new line…",
                ActionKind::EditShortcut(EditCommand::NewLine),
            ));
        }
        "minimize"
        | "minimize window"
        | "minimize the window"
        | "minimize active window"
        | "minimize the active window"
        | "minimize this"
        | "minimize this window"
        | "minimise"
        | "minimise window"
        | "minimise the window"
        | "minimise this"
        | "minimise this window"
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
        | "maximize the window"
        | "maximize active window"
        | "maximize the active window"
        | "maximize this"
        | "maximize this window"
        | "maximise"
        | "maximise window"
        | "maximise the window"
        | "maximise this"
        | "maximise this window"
        | "full screen"
        | "fullscreen"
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

    if let Some(app_name) = lower
        .strip_prefix("close the current tab in ")
        .or_else(|| lower.strip_prefix("close the current tab of "))
        .or_else(|| lower.strip_prefix("close current tab in "))
        .or_else(|| lower.strip_prefix("close current tab of "))
        .or_else(|| lower.strip_prefix("close the tab in "))
        .or_else(|| lower.strip_prefix("close the tab of "))
        .or_else(|| lower.strip_prefix("close this tab in "))
        .or_else(|| lower.strip_prefix("close this tab of "))
        .or_else(|| lower.strip_prefix("close tab in "))
        .or_else(|| lower.strip_prefix("close tab of "))
        .or_else(|| lower.strip_prefix("close tab on "))
        .or_else(|| {
            lower
                .strip_prefix("close the ")
                .or_else(|| lower.strip_prefix("close this "))
                .or_else(|| lower.strip_prefix("close "))
                .and_then(|s| s.strip_suffix(" tab"))
        })
    {
        let app_name = app_name
            .trim()
            .trim_start_matches("the ")
            .trim_end_matches(" please")
            .trim_end_matches(" for me")
            .trim_end_matches(',')
            .trim();
        let tab_app = match app_name {
            "chrome" | "google chrome" => Some(("Chrome", vec!["chrome"])),
            "edge" | "microsoft edge" => Some(("Edge", vec!["msedge"])),
            "firefox" => Some(("Firefox", vec!["firefox"])),
            "brave" => Some(("Brave", vec!["brave"])),
            "notepad" | "note pad" | "node pad" => Some(("Notepad", vec!["notepad"])),
            "explorer" | "file explorer" => Some(("Explorer", vec!["explorer"])),
            "terminal" | "windows terminal" => Some(("Terminal", vec!["windowsterminal"])),
            _ => None,
        };
        if let Some((subject, verify_exes)) = tab_app {
            let mut action = local(&format!("Closing {subject} tab…"), ActionKind::CloseTab);
            action.subject = subject.into();
            action.verify_exes = verify_exes;
            return Some(action);
        }
    }

    if let Some(target) = lower
        .strip_prefix("close the ")
        .or_else(|| lower.strip_prefix("close this "))
        .or_else(|| lower.strip_prefix("close that "))
        .or_else(|| lower.strip_prefix("close my "))
        .or_else(|| lower.strip_prefix("close "))
        .or_else(|| lower.strip_prefix("quit the "))
        .or_else(|| lower.strip_prefix("quit "))
        .or_else(|| lower.strip_prefix("exit the "))
        .or_else(|| lower.strip_prefix("exit "))
        .or_else(|| lower.strip_prefix("shut down "))
    {
        let mut target = target.trim();
        loop {
            let trimmed = [" please", " for me", " app", " application", " window"]
                .iter()
                .find_map(|suffix| target.strip_suffix(suffix))
                .map(|s| s.trim_end_matches([',', ' ']));
            let Some(next) = trimmed else { break };
            target = next;
        }
        let mut action = match target {
            "browser" => {
                let mut a = local("", ActionKind::CloseActive);
                a.subject = "Browser".into();
                a.verify_exes = vec!["chrome", "msedge", "firefox", "brave"];
                a
            }
            "zed" | "vscode" => {
                let mut a = local("", ActionKind::CloseActive);
                let (name, exe) = if target == "zed" {
                    ("Zed", "zed")
                } else {
                    ("VS Code", "code")
                };
                a.subject = name.into();
                a.verify_exes = vec![exe];
                a
            }
            _ => known_open(target).filter(|a| a.kind == ActionKind::Launch && !a.verify_exes.is_empty())?,
        };
        action.label = format!("Closing {}…", action.subject);
        action.kind = ActionKind::CloseActive;
        action.target.clear();
        return Some(action);
    }

    if let Some(app_name) = lower
        .strip_prefix("return to ")
        .or_else(|| lower.strip_prefix("switch back to "))
        .or_else(|| lower.strip_prefix("go back to "))
        .or_else(|| lower.strip_prefix("back to "))
        .or_else(|| lower.strip_prefix("switch to "))
        .or_else(|| lower.strip_prefix("focus on "))
        .or_else(|| lower.strip_prefix("focus "))
    {
        let mut app_name = app_name.trim().trim_start_matches("the ").trim();
        if matches!(
            app_name,
            "previous application" | "previous app" | "previous window" | "last application" | "last app"
        ) {
            return Some(local("Switching to previous application…", ActionKind::SwitchWindow));
        }
        loop {
            let trimmed = [" please", " for me", " app", " application", " window"]
                .iter()
                .find_map(|suffix| app_name.strip_suffix(suffix))
                .map(|s| s.trim_end_matches([',', ' ']));
            let Some(next) = trimmed else { break };
            app_name = next;
        }
        if matches!(
            app_name,
            "previous application" | "previous app" | "previous window" | "last application" | "last app"
        ) {
            return Some(local("Switching to previous application…", ActionKind::SwitchWindow));
        }
        if let Some(found) = known_open(app_name).filter(|a| a.kind == ActionKind::Launch && !a.verify_exes.is_empty())
        {
            return Some(FastAction {
                label: format!("Switching to {}…", found.subject),
                subject: found.subject,
                kind: ActionKind::SwitchWindow,
                target: String::new(),
                verify_exes: found.verify_exes,
                verify_titles: found.verify_titles,
            });
        }
    }

    let system = match lower.as_str() {
        "volume up" | "increase volume" | "turn up the volume" | "turn the volume up" | "turn volume up"
        | "raise volume" | "raise the volume" | "louder" | "volume higher" => {
            Some(("Increasing volume", ActionKind::AdjustVolume(5)))
        }
        "volume down"
        | "decrease volume"
        | "turn down the volume"
        | "turn the volume down"
        | "turn volume down"
        | "lower volume"
        | "lower the volume"
        | "quieter"
        | "volume lower" => Some(("Decreasing volume", ActionKind::AdjustVolume(-5))),
        "play" | "play the video" | "play video" | "play media" | "resume" | "resume media" | "resume music"
        | "resume playback" => {
            Some(("Playing media", ActionKind::Media(MediaCommand::Play)))
        }
        "pause" | "pause the video" | "pause video" | "pause media" | "pause music" | "pause playback" => {
            Some(("Pausing media", ActionKind::Media(MediaCommand::Pause)))
        }
        "take a screenshot" | "take screenshot" | "screenshot" | "capture screenshot" | "capture screen" => {
            Some(("Taking screenshot", ActionKind::Screenshot))
        }
        "switch window"
        | "switch windows"
        | "previous window"
        | "next window"
        | "alt tab"
        | "previous application"
        | "last app" => {
            Some(("Switching windows", ActionKind::SwitchWindow))
        }
        "mute" | "mute volume" | "mute the volume" | "mute system volume" | "mute audio" | "mute the audio"
        | "mute sound" | "mute the sound" => Some(("Muting volume", ActionKind::Mute(true))),
        "unmute"
        | "unmute volume"
        | "unmute the volume"
        | "unmute system volume"
        | "unmute audio"
        | "unmute the audio"
        | "unmute sound"
        | "unmute the sound" => Some(("Unmuting volume", ActionKind::Mute(false))),
        "play pause" | "play/pause" | "play or pause" | "play or pause media" | "toggle media playback" => {
            Some(("Toggling playback", ActionKind::Media(MediaCommand::PlayPause)))
        }
        "next track" | "next song" | "skip" | "skip track" | "skip song" | "skip this song" | "skip this track" => {
            Some(("Skipping to the next track", ActionKind::Media(MediaCommand::Next)))
        }
        "previous track" | "previous song" | "prev track" | "prev song" | "last track" | "last song" => {
            Some(("Going to the previous track", ActionKind::Media(MediaCommand::Previous)))
        }
        _ => lower
            .strip_prefix("set volume to ")
            .or_else(|| lower.strip_prefix("set the volume to "))
            .or_else(|| lower.strip_prefix("set system volume to "))
            .or_else(|| lower.strip_prefix("volume to "))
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
        .or_else(|| lower.strip_prefix("search my files for "))
        .or_else(|| lower.strip_prefix("find files named "))
        .or_else(|| lower.strip_prefix("search all drives for "))
        .or_else(|| lower.strip_prefix("search this pc for "))
    {
        let query = clean[lower.len() - query.len()..].trim();
        if !query.is_empty() {
            let all_drives = lower.starts_with("search all drives for ") || lower.starts_with("search this pc for ");
            return Some(FastAction {
                label: "Searching files…".into(),
                subject: if all_drives {
                    "This PC search"
                } else {
                    "user folder search"
                }
                .into(),
                kind: ActionKind::SearchFiles { all_drives },
                target: query.into(),
                verify_exes: vec!["explorer"],
                verify_titles: vec!["search results"],
            });
        }
    }

    // Web searches: English ("search <q>", "google <q>") + Hinglish ("<q> search karo").
    let yt_query = lower
        .strip_prefix("search in youtube for ")
        .or_else(|| lower.strip_prefix("search on youtube for "))
        .or_else(|| lower.strip_prefix("search youtube for "))
        .or_else(|| lower.strip_prefix("search in youtube "))
        .or_else(|| lower.strip_prefix("search on youtube "))
        .or_else(|| lower.strip_prefix("youtube search "))
        .map(|q| clean[lower.len() - q.len()..].trim())
        .or_else(|| {
            let body_prefix = ["search for ", "search ", "look up ", "find "]
                .into_iter()
                .find(|p| lower.starts_with(p))?;
            let rest_lower = &lower[body_prefix.len()..];
            let sfx = [" on youtube", " in youtube"]
                .into_iter()
                .find(|s| rest_lower.ends_with(s))?;
            let end = clean.len() - sfx.len();
            Some(clean.get(body_prefix.len()..end)?.trim())
        });
    if let Some(q) = yt_query
        && !q.is_empty()
    {
        return Some(FastAction {
            label: format!("Searching YouTube: {q}"),
            subject: "YouTube".into(),
            kind: ActionKind::OpenUrl,
            target: format!("https://www.youtube.com/results?search_query={}", url_encode_query(q)),
            verify_exes: vec!["chrome", "msedge", "firefox", "brave"],
            verify_titles: vec!["youtube"],
        });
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
    if let Some(action) = parse_chrome_profile_command(&clean, &lower) {
        return Some(action);
    }
    if let Some(action) = parse_ui_control(&clean, &lower) {
        return Some(action);
    }
    let web_query = lower
        .strip_prefix("search google for ")
        .or_else(|| lower.strip_prefix("search in google for "))
        .or_else(|| lower.strip_prefix("search on google for "))
        .or_else(|| lower.strip_prefix("search in google "))
        .or_else(|| lower.strip_prefix("search on google "))
        .or_else(|| lower.strip_prefix("search the web for "))
        .or_else(|| lower.strip_prefix("look up "))
        .or_else(|| lower.strip_prefix("search for "))
        .or_else(|| lower.strip_prefix("google "))
        .or_else(|| lower.strip_prefix("search "))
        .map(|q| {
            let raw = clean[lower.len() - q.len()..].trim();
            let rl = raw.to_ascii_lowercase();
            [" on google", " in google", " on the web"]
                .into_iter()
                .find_map(|sfx| rl.ends_with(sfx).then(|| raw[..raw.len() - sfx.len()].trim()))
                .unwrap_or(raw)
        });
    if let Some(q) = web_query
        && !q.is_empty()
    {
        if active_site == Some("youtube")
            && !lower.contains("google")
            && !lower.contains("the web")
        {
            return Some(local(
                &format!("Searching YouTube for {q}…"),
                ActionKind::UiControl(UiControlOp::TypeInField {
                    field: "search".into(),
                    text: q.into(),
                }),
            ));
        }
        return Some(FastAction {
            label: format!("Searching: {q}"),
            subject: "Browser".into(),
            kind: ActionKind::OpenUrl,
            target: format!("https://www.google.com/search?q={}", url_encode_query(q)),
            verify_exes: vec!["chrome", "msedge", "firefox", "brave"],
            verify_titles: vec!["google"],
        });
    }

    // Safe navigation phrases restricted strictly to existing known_open websites.
    if let Some(site) = lower
        .strip_prefix("take me to the ")
        .or_else(|| lower.strip_prefix("take me to "))
        .or_else(|| lower.strip_prefix("go to the "))
        .or_else(|| lower.strip_prefix("go to "))
    {
        let mut site = site.trim();
        for suffix in [" please", " for me"] {
            if site.ends_with(suffix) {
                site = site[..site.len() - suffix.len()].trim_end_matches([',', ' ']);
            }
        }
        return known_open(site).filter(|action| action.kind == ActionKind::OpenUrl);
    }

    // App / Website launch: English prefixes ("open <x>") or Hinglish suffixes ("<x> kholo / open karo / chalao").
    let name = if let Some(prefix) = [
        "open the app ",
        "open app ",
        "open the ",
        "open a ",
        "open, ",
        "open ",
        "launch the app ",
        "launch the ",
        "launch a ",
        "launch, ",
        "launch ",
        "start the ",
        "start ",
    ]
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
    for suffix in [" please", " for me", " app", " application"] {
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

fn parse_chrome_profile_command(clean: &str, lower: &str) -> Option<FastAction> {
    let profile = [
        "select the chrome profile ",
        "select chrome profile ",
        "select the profile ",
        "select profile ",
        "open chrome with profile ",
        "open chrome profile ",
        "open the chrome profile ",
        "open profile ",
        "open the profile ",
        "use chrome profile ",
        "use the chrome profile ",
        "use profile ",
        "switch to chrome profile ",
        "switch to profile ",
        "choose chrome profile ",
        "choose profile ",
        "pick chrome profile ",
        "pick profile ",
        "open chrome as ",
    ]
    .into_iter()
    .find_map(|p| {
        lower.starts_with(p).then(|| clean[p.len()..].trim())
    })
    .or_else(|| {
        if let Some(body_low) = lower.strip_suffix(" profile") {
            for verb in ["select the ", "select ", "open the ", "open ", "use the ", "use "] {
                if let Some(rest_low) = body_low.strip_prefix(verb) {
                    let start = verb.len();
                    let end = clean.len() - " profile".len();
                    if end > start && !rest_low.trim().is_empty() {
                        let name = clean[start..end].trim();
                        return Some(
                            name.strip_prefix("chrome ")
                                .or_else(|| name.strip_prefix("Chrome "))
                                .unwrap_or(name)
                                .trim(),
                        );
                    }
                }
            }
        }
        None
    })?;
    let profile = profile
        .trim_end_matches(['.', '!', '?'])
        .trim()
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(profile.trim_end_matches(['.', '!', '?']).trim());
    if profile.is_empty() || profile.len() > 64 {
        return None;
    }
    Some(FastAction {
        label: format!("Selecting Chrome profile {profile}…"),
        subject: "Chrome".into(),
        kind: ActionKind::SelectChromeProfile,
        target: profile.into(),
        verify_exes: vec!["chrome"],
        verify_titles: Vec::new(),
    })
}

fn parse_ordinal_word(word: &str) -> Option<usize> {
    match word {
        "first" | "1st" | "1" => Some(1),
        "second" | "2nd" | "2" => Some(2),
        "third" | "3rd" | "3" => Some(3),
        "fourth" | "4th" | "4" => Some(4),
        "fifth" | "5th" | "5" => Some(5),
        "sixth" | "6th" | "6" => Some(6),
        "seventh" | "7th" | "7" => Some(7),
        "eighth" | "8th" | "8" => Some(8),
        "ninth" | "9th" | "9" => Some(9),
        "tenth" | "10th" | "10" => Some(10),
        _ => None,
    }
}

fn parse_ui_control(clean: &str, lower: &str) -> Option<FastAction> {
    if matches!(
        lower,
        "read result"
            | "read the result"
            | "read display"
            | "read the display"
            | "what does it say"
            | "what is the result"
            | "what is displayed"
            | "what does the result say"
    ) {
        return Some(local("Reading visible result…", ActionKind::UiControl(UiControlOp::ReadResult)));
    }

    if matches!(
        lower,
        "select a video result"
            | "select video result"
            | "select the video result"
            | "click a video result"
            | "click video result"
            | "click the video result"
            | "open a video result"
            | "open video result"
            | "open the video result"
            | "play a video result"
            | "play video result"
            | "play the video result"
            | "select a video"
            | "click a video"
            | "open a video"
    ) {
        return Some(local(
            "Selecting video result #1…",
            ActionKind::UiControl(UiControlOp::ClickOrdinal {
                ordinal: 1,
                kind_hint: "video".into(),
            }),
        ));
    }

    // Ordinal selection: "click the second result", "select first video", "open the 1st link".
    for verb in ["click ", "press ", "select ", "choose ", "pick ", "open ", "play "] {
        if let Some(rest) = lower.strip_prefix(verb) {
            let mut rest = rest.trim().trim_start_matches("on ").trim_start_matches("the ").trim();
            for suffix in [" please", " for me"] {
                rest = rest.strip_suffix(suffix).unwrap_or(rest).trim();
            }
            let mut parts = rest.split_whitespace();
            if let Some(ord_word) = parts.next()
                && let Some(ordinal) = parse_ordinal_word(ord_word)
            {
                let kind_word = parts.next().unwrap_or("");
                let trailing_ok = match parts.next() {
                    None => true,
                    Some("result" | "results") if matches!(kind_word, "video" | "videos" | "search") => {
                        parts.next().is_none()
                    }
                    _ => false,
                };
                if trailing_ok && matches!(
                    kind_word,
                    "result"
                        | "results"
                        | "video"
                        | "videos"
                        | "link"
                        | "links"
                        | "item"
                        | "items"
                        | "option"
                        | "options"
                        | "button"
                        | "buttons"
                        | "tab"
                        | "tabs"
                        | "card"
                        | "profile"
                ) {
                    let kind_hint = match kind_word {
                        "results" => "result",
                        "videos" => "video",
                        "links" => "link",
                        "items" => "item",
                        "options" => "option",
                        "buttons" => "button",
                        "tabs" => "tab",
                        other => other,
                    };
                    return Some(local(
                        &format!("Selecting {kind_hint} #{ordinal}…"),
                        ActionKind::UiControl(UiControlOp::ClickOrdinal {
                            ordinal,
                            kind_hint: kind_hint.into(),
                        }),
                    ));
                }
            }
        }
    }

    // Type/search into a specific named field: "search for X in the search bar", "type X into Y".
    for prefix in ["search for ", "search ", "type ", "write ", "enter "] {
        if lower.starts_with(prefix) && clean.len() > prefix.len() {
            let body = &clean[prefix.len()..];
            let body_low = &lower[prefix.len()..];
            for marker in [
                " within the ",
                " within ",
                " inside the ",
                " inside ",
                " into the ",
                " into ",
                " in the ",
                " in ",
                " using the ",
                " using ",
                " on the ",
                " on ",
            ] {
                if let Some(pos) = body_low.rfind(marker) {
                    let text = body[..pos].trim();
                    let field = body_low[pos + marker.len()..].trim();
                    if !text.is_empty()
                        && !field.is_empty()
                        && !matches!(field, "notepad" | "youtube" | "google")
                        && (field.contains("field")
                            || field.contains("box")
                            || field.contains("bar")
                            || field.contains("input")
                            || field.contains("search"))
                    {
                        return Some(local(
                            &format!("Typing in {field}…"),
                            ActionKind::UiControl(UiControlOp::TypeInField {
                                field: field.into(),
                                text: text.into(),
                            }),
                        ));
                    }
                }
            }
        }
    }

    // Focus field: "focus <field>"
    if let Some(rest) = lower
        .strip_prefix("focus on the ")
        .or_else(|| lower.strip_prefix("focus on "))
        .or_else(|| lower.strip_prefix("focus the "))
        .or_else(|| lower.strip_prefix("focus "))
    {
        let field = rest.trim();
        if !field.is_empty() && field.len() <= 80 {
            return Some(local(
                &format!("Focusing {field}…"),
                ActionKind::UiControl(UiControlOp::FocusField(clean[clean.len() - rest.len()..].trim().into())),
            ));
        }
    }

    // Named selection / click: "select <name>", "click <name>".
    for (prefix, is_select) in [
        ("select the ", true),
        ("select ", true),
        ("choose the ", true),
        ("choose ", true),
        ("pick the ", true),
        ("pick ", true),
        ("click on the ", false),
        ("click on ", false),
        ("click the ", false),
        ("click ", false),
        ("press the ", false),
        ("press ", false),
        ("tap the ", false),
        ("tap ", false),
    ] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let name = clean[clean.len() - rest.len()..].trim();
            if !name.is_empty() && name.len() <= 80 {
                let op = if is_select {
                    UiControlOp::SelectNamed(name.into())
                } else {
                    UiControlOp::ClickNamed(name.into())
                };
                return Some(local(&format!("Targeting {name}…"), ActionKind::UiControl(op)));
            }
        }
    }
    None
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
            "notepad" | "note pad" | "node pad" | "notepads" | "note pads" => (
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
    fn measure_local_command_routing() {
        use std::hint::black_box;
        use std::time::Instant;
        let examples = [
            "what's two plus two",
            "16 times 4",
            "divided by",
            "open notepad",
            "open calculator",
            "open google",
            "notepad kholo",
            "minimize",
            "maximize",
            "restore",
            "switch window",
            "close notepad",
            "close the notepad",
            "close this",
            "close that",
            "close it",
            "mute",
            "unmute",
            "set volume to 50%",
            "volume up",
            "volume down",
            "take screenshot",
            "search google for python",
            "search files for fixture",
            "new tab",
            "create a new tab",
            "close tab",
            "write 1 2 3",
            "play",
            "pause",
            "next track",
            "previous track",
            "start listening",
            "stop speaking",
            "go to sleep",
            "cancel",
            "Argus wake up",
        ];
        let mut times = Vec::new();
        for _ in 0..if cfg!(debug_assertions) { 1 } else { 100 } {
            for text in examples {
                let text = black_box(text);
                let start = Instant::now();
                let matched = listening_command(text).is_some()
                    || arithmetic_reply(text, false).is_some()
                    || match_fast(text).is_some();
                times.push(start.elapsed());
                assert!(matched, "{text}");
            }
        }
        times.sort_unstable();
        eprintln!(
            "Local routing n={} median={:?} p99={:?} max={:?}",
            times.len(),
            times[times.len() / 2],
            times[times.len() * 99 / 100],
            times.last().unwrap()
        );
    }

    #[test]
    fn spoken_numbers_and_invalid_division_stay_local() {
        assert_eq!(
            arithmetic_reply("WHAT IS TOO PLUS TO", true).unwrap(),
            "The answer is 4."
        );
        assert_eq!(
            arithmetic_reply("what’s two plus two", false).unwrap(),
            "The answer is 4."
        );
        assert!(arithmetic_reply("to plus too", false).is_none());
        assert!(arithmetic_reply("open two plus two documents", true).is_none());
        assert_eq!(
            arithmetic_reply("5 / (1 - 1)", false).unwrap(),
            "I can't divide by zero."
        );
        assert_eq!(
            arithmetic_reply("divided by", true).unwrap(),
            "Which numbers should I divide?"
        );
    }

    #[test]
    fn digit_dictation_does_not_rewrite_prose_or_typed_commands() {
        for input in ["RIGHT ONE TWO THREE", "Write 1, two, 3.", "type one two three"] {
            let action = spoken_digits(input).unwrap();
            assert_eq!(action.kind, ActionKind::Write);
            assert_eq!(action.target, "1 2 3");
            assert_eq!(action.verify_exes, ["notepad"]);
        }
        for input in [
            "right now",
            "right two",
            "right three times",
            "write one two three and send",
            "right 1 2\n3",
        ] {
            assert!(spoken_digits(input).is_none(), "{input}");
        }
        assert!(match_fast("right one two three").is_none());
        assert_eq!(match_fast("write one two three").unwrap().target, "one two three");
        assert_eq!(
            match_fast("write 1 2 3 4 5 6 in notepad").unwrap().target,
            "1 2 3 4 5 6"
        );
        assert_eq!(match_fast("type hello into the notepad").unwrap().target, "hello");
        assert!(match_fast("write hello in chrome").is_none());
    }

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
    fn paired_commands_and_search_are_local() {
        use ActionKind::*;
        for (command, kind) in [
            ("create a new tab", NewTab),
            ("close tab", CloseTab),
            ("restore", RestoreActive),
            ("write 1 2 3", Write),
            ("volume up", AdjustVolume(5)),
            ("volume down", AdjustVolume(-5)),
            ("set volume to 0%", SetVolume(0)),
            ("set volume to 100%", SetVolume(100)),
            ("play", Media(MediaCommand::Play)),
            ("pause", Media(MediaCommand::Pause)),
            ("next track", Media(MediaCommand::Next)),
            ("previous track", Media(MediaCommand::Previous)),
            ("close the terminal", CloseActive),
            ("close it", CloseActive),
        ] {
            assert_eq!(match_fast(command).unwrap().kind, kind, "{command}");
        }
        assert_eq!(match_fast("Please write Hello!").unwrap().target, "Hello!");
        assert_eq!(
            match_fast("search google for python").unwrap().target,
            "https://www.google.com/search?q=python"
        );
        let search = match_fast("search files for a b").unwrap();
        assert_eq!(search.kind, ActionKind::SearchFiles { all_drives: false });
        assert_eq!(
            match_fast("search this PC for abc").unwrap().kind,
            ActionKind::SearchFiles { all_drives: true }
        );
        assert_eq!(search.target, "a b");
        assert!(incomplete_division("divided by"));
        assert_eq!(calculate("16 divided by 4").as_deref(), Some("4"));
        assert!(match_fast("write abc\nsubmit").is_none());
        assert!(match_fast("close google").is_none());
        // YouTube & Google natural search phrasing
        for phrase in [
            "search in youtube for rust tutorials",
            "search in youtube rust tutorials",
            "search rust tutorials on youtube",
            "search for rust tutorials in youtube",
            "look up rust tutorials on youtube",
        ] {
            let act = match_fast(phrase).unwrap_or_else(|| panic!("missed: {phrase}"));
            assert_eq!(act.kind, ActionKind::OpenUrl);
            assert_eq!(
                act.target,
                "https://www.youtube.com/results?search_query=rust+tutorials"
            );
        }
        for phrase in [
            "search in google for rust",
            "search rust on google",
            "look up rust on google",
        ] {
            let act = match_fast(phrase).unwrap_or_else(|| panic!("missed: {phrase}"));
            assert_eq!(act.target, "https://www.google.com/search?q=rust");
        }
        // Named-app tab close
        for phrase in [
            "close the tab of chrome",
            "close tab in chrome",
            "close the current tab in chrome",
            "close chrome tab",
        ] {
            let act = match_fast(phrase).unwrap_or_else(|| panic!("missed: {phrase}"));
            assert_eq!(act.kind, ActionKind::CloseTab);
            assert_eq!(act.verify_exes, vec!["chrome"]);
        }
        let np_tab = match_fast("close the notepad tab").unwrap();
        assert_eq!(np_tab.kind, ActionKind::CloseTab);
        assert_eq!(np_tab.verify_exes, vec!["notepad"]);
        for text in [
            "Argus wake up",
            "start listening",
            "stop listening",
            "go to sleep",
            "cancel",
            "stop speaking",
        ] {
            assert!(listening_command(text).is_some());
            assert!(match_fast(text).is_none());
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

    #[test]
    fn stt_phrasing_aliases_match_safely() {
        use ActionKind::*;

        // Write / type in/on/inside notepad aliases.
        for (input, expected) in [
            ("write hello on notepad", "hello"),
            ("write hello on the notepad", "hello"),
            ("type 123 inside notepad", "123"),
            ("type 123 inside the notepad", "123"),
            ("write notes on note pad", "notes"),
            ("write notes on the note pad", "notes"),
            ("write test in node pad", "test"),
            ("write test on node pad", "test"),
        ] {
            let action = match_fast(input).unwrap_or_else(|| panic!("missed: {input}"));
            assert_eq!(action.kind, Write, "{input}");
            assert_eq!(action.target, expected, "{input}");
            assert_eq!(action.verify_exes, ["notepad"], "{input}");
        }

        // Window management aliases.
        for (input, kind) in [
            ("restore the window", RestoreActive),
            ("unmaximize", RestoreActive),
            ("unminimize", RestoreActive),
            ("add a new tab", NewTab),
            ("add new tab", NewTab),
            ("minimize the window", MinimizeActive),
            ("minimize active window", MinimizeActive),
            ("minimize the active window", MinimizeActive),
            ("minimise", MinimizeActive),
            ("minimise window", MinimizeActive),
            ("minimise the window", MinimizeActive),
            ("minimise this", MinimizeActive),
            ("minimise this window", MinimizeActive),
            ("maximize the window", MaximizeActive),
            ("maximize active window", MaximizeActive),
            ("maximize the active window", MaximizeActive),
            ("maximise", MaximizeActive),
            ("maximise window", MaximizeActive),
            ("maximise the window", MaximizeActive),
            ("maximise this", MaximizeActive),
            ("maximise this window", MaximizeActive),
            ("fullscreen", MaximizeActive),
            ("close notepad please", CloseActive),
            ("close the chrome for me", CloseActive),
            ("close browser, please", CloseActive),
        ] {
            let action = match_fast(input).unwrap_or_else(|| panic!("missed: {input}"));
            assert_eq!(action.kind, kind, "{input}");
        }

        // Volume, audio, media, screenshot, and window switching aliases.
        for (input, kind) in [
            ("turn the volume up", AdjustVolume(5)),
            ("turn volume up", AdjustVolume(5)),
            ("raise volume", AdjustVolume(5)),
            ("raise the volume", AdjustVolume(5)),
            ("louder", AdjustVolume(5)),
            ("volume higher", AdjustVolume(5)),
            ("turn the volume down", AdjustVolume(-5)),
            ("turn volume down", AdjustVolume(-5)),
            ("lower volume", AdjustVolume(-5)),
            ("lower the volume", AdjustVolume(-5)),
            ("quieter", AdjustVolume(-5)),
            ("volume lower", AdjustVolume(-5)),
            ("mute the volume", Mute(true)),
            ("mute audio", Mute(true)),
            ("mute the audio", Mute(true)),
            ("mute sound", Mute(true)),
            ("mute the sound", Mute(true)),
            ("unmute the volume", Mute(false)),
            ("unmute audio", Mute(false)),
            ("unmute the audio", Mute(false)),
            ("unmute sound", Mute(false)),
            ("unmute the sound", Mute(false)),
            ("set the volume to 40%", SetVolume(40)),
            ("volume to 25 percent", SetVolume(25)),
            ("resume", Media(MediaCommand::Play)),
            ("resume media", Media(MediaCommand::Play)),
            ("resume music", Media(MediaCommand::Play)),
            ("pause music", Media(MediaCommand::Pause)),
            ("skip", Media(MediaCommand::Next)),
            ("skip track", Media(MediaCommand::Next)),
            ("skip song", Media(MediaCommand::Next)),
            ("skip this song", Media(MediaCommand::Next)),
            ("skip this track", Media(MediaCommand::Next)),
            ("prev track", Media(MediaCommand::Previous)),
            ("prev song", Media(MediaCommand::Previous)),
            ("last track", Media(MediaCommand::Previous)),
            ("last song", Media(MediaCommand::Previous)),
            ("screenshot", Screenshot),
            ("capture screenshot", Screenshot),
            ("capture screen", Screenshot),
            ("next window", SwitchWindow),
            ("alt tab", SwitchWindow),
        ] {
            let action = match_fast(input).unwrap_or_else(|| panic!("missed: {input}"));
            assert_eq!(action.kind, kind, "{input}");
        }

        // Search aliases (including stripping "for" cleanly on YouTube/Google).
        assert_eq!(
            match_fast("search my files for report").unwrap().kind,
            SearchFiles { all_drives: false }
        );
        assert_eq!(
            match_fast("search on youtube for cats").unwrap().target,
            "https://www.youtube.com/results?search_query=cats"
        );
        assert_eq!(
            match_fast("youtube search lo fi").unwrap().target,
            "https://www.youtube.com/results?search_query=lo+fi"
        );
        assert_eq!(
            match_fast("search on google rust").unwrap().target,
            "https://www.google.com/search?q=rust"
        );
        assert_eq!(
            match_fast("search the web for weather").unwrap().target,
            "https://www.google.com/search?q=weather"
        );

        // Safe navigation strictly limited to known_open websites.
        assert_eq!(
            match_fast("take me to youtube").unwrap().target,
            "https://www.youtube.com"
        );
        assert_eq!(
            match_fast("take me to the github, please").unwrap().target,
            "https://github.com"
        );
        assert_eq!(match_fast("go to reddit").unwrap().target, "https://www.reddit.com");
        assert_eq!(
            match_fast("go to the chatgpt for me").unwrap().target,
            "https://chatgpt.com"
        );
        // Must NOT launch arbitrary apps/paths or override listening commands.
        assert!(match_fast("take me to notepad").is_none());
        assert!(match_fast("go to cmd").is_none());
        assert!(match_fast("take me to example.com").is_none());
        assert!(match_fast("go to sleep").is_none());
        // Compound refusal and approval checks stay intact.
        assert!(match_fast("take me to youtube and mute").is_none());
        assert!(match_fast("minimize then open chrome").is_none());
        assert!(literal_needs_approval("please send this token"));
    }

    #[test]
    fn overhaul_false_positives_and_browser_editing_actions() {
        use ActionKind::*;

        // Ordinary prose in verified non-password Notepad must NOT trigger keyword false positives.
        for (cmd, expected_text) in [
            (
                "write \"Please send me the notes\" in notepad",
                "Please send me the notes",
            ),
            ("write login page design in notepad", "login page design"),
            ("write bhej do in notepad", "bhej do"),
            ("write password guidelines in notepad", "password guidelines"),
            ("write API tokens in notepad", "API tokens"),
        ] {
            let act = match_fast(cmd).unwrap_or_else(|| panic!("missed: {cmd}"));
            assert_eq!(act.kind, Write, "{cmd}");
            assert_eq!(act.target, expected_text, "{cmd}");
            assert!(
                !literal_needs_approval_for_target("notepad", &act.target),
                "false positive on notepad literal: {cmd}"
            );
        }
        // Creative/essay prompts still route to the AI brain instead of typing literally.
        assert!(match_fast("write about passwords").is_none());
        assert!(match_fast("write an article about passwords").is_none());

        // Non-Notepad targets still apply keyword approval checks.
        assert!(literal_needs_approval_for_target("chrome", "please send this token"));
        assert!(literal_needs_approval_for_target("unknown", "delete everything"));

        // High-confidence secret literals STILL ask even in Notepad.
        assert!(literal_needs_approval_for_target(
            "notepad",
            "sk-1234567890abcdefghijklmnop"
        ));
        assert!(literal_needs_approval_for_target(
            "notepad",
            "ghp_1234567890abcdefghijklmnopqrstuv"
        ));
        assert!(literal_needs_approval_for_target(
            "notepad",
            "nvapi-1234567890abcdefghijklmnop"
        ));

        // Search queries containing sensitive words route cleanly to Google/YouTube URLs.
        assert_eq!(
            match_fast("search google for how to delete a Git branch")
                .unwrap()
                .target,
            "https://www.google.com/search?q=how+to+delete+a+Git+branch"
        );
        assert_eq!(
            match_fast("search youtube for how to buy a laptop").unwrap().target,
            "https://www.youtube.com/results?search_query=how+to+buy+a+laptop"
        );

        // Browser tab switching, restore, navigation, and scrolling.
        for (cmd, expected) in [
            ("next tab", NextTab),
            ("switch to next tab", NextTab),
            ("previous tab", PrevTab),
            ("prev tab", PrevTab),
            ("restore closed tab", RestoreTab),
            ("reopen closed tab", RestoreTab),
            ("go back", BrowserBack),
            ("go forward", BrowserForward),
            ("refresh page", BrowserRefresh),
            ("reload", BrowserRefresh),
            ("scroll down", ScrollDown),
            ("scroll up", ScrollUp),
        ] {
            assert_eq!(match_fast(cmd).unwrap().kind, expected, "{cmd}");
        }

        // Ordinary editing shortcuts.
        for (cmd, expected) in [
            ("select all", EditShortcut(EditCommand::SelectAll)),
            ("copy", EditShortcut(EditCommand::Copy)),
            ("paste", EditShortcut(EditCommand::Paste)),
            ("cut", EditShortcut(EditCommand::Cut)),
            ("undo", EditShortcut(EditCommand::Undo)),
            ("redo", EditShortcut(EditCommand::Redo)),
            ("new line", EditShortcut(EditCommand::NewLine)),
            ("press enter", EditShortcut(EditCommand::NewLine)),
        ] {
            assert_eq!(match_fast(cmd).unwrap().kind, expected, "{cmd}");
        }
    }

    #[test]
    fn phase2_lifecycle_commands_distinguish_task_cancel_from_session_end() {
        use ListeningCommand::*;
        assert_eq!(listening_command("cancel current task"), Some(CancelTask));
        assert_eq!(listening_command("cancel task"), Some(CancelTask));
        assert_eq!(listening_command("never mind"), Some(CancelTask));
        assert_eq!(listening_command("end session"), Some(EndSession));
        assert_eq!(listening_command("stop session"), Some(EndSession));
        assert_eq!(listening_command("goodbye"), Some(EndSession));
        assert_eq!(listening_command("bye argus"), Some(EndSession));
        assert_eq!(listening_command("stop listening"), Some(Sleep));
        assert_eq!(listening_command("go to sleep"), Some(Sleep));
        assert_eq!(listening_command("wake up"), Some(Listen));
        assert_eq!(listening_command("stop speaking"), Some(Silence));
        assert_eq!(listening_command("stop"), Some(Stop));
        assert_eq!(listening_command("open chrome"), None);
    }

    #[test]
    fn normalizes_stt_whitespace_and_sentencepiece_artifacts() {
        use ActionKind::*;
        assert_eq!(match_fast("\u{2581}Open   Notepad.").unwrap().kind, Launch);
        assert_eq!(match_fast("Open  Calculator!").unwrap().target, "calc");
        assert_eq!(match_fast("Open, Chrome.").unwrap().target, "chrome");
        assert_eq!(match_fast("Write  Hello World.").unwrap().target, "Hello World");
        assert_eq!(
            match_fast("Search YouTube for React tutorials.").unwrap().target,
            "https://www.youtube.com/results?search_query=React+tutorials"
        );
    }

    #[test]
    fn notepad_right_homophone_is_scoped_and_safe() {
        use ActionKind::*;
        // Unscoped bare "right ..." still does not trigger typing or break existing guards.
        assert!(match_fast("right one two three").is_none());
        assert!(match_fast("Right hello world").is_none());
        // Explicit Notepad target works without active window context.
        assert_eq!(
            match_fast("Right hello world in notepad").unwrap().target,
            "hello world"
        );
        // Active Notepad context maps speech homophone "Right <literal>" -> Write.
        let action = match_fast_with_app("Right Hello World", Some("notepad")).unwrap();
        assert_eq!(action.kind, Write);
        assert_eq!(action.target, "Hello World");
        // Directional/mouse phrases are never misrouted as dictation even inside Notepad.
        assert!(match_fast_with_app("Right click", Some("notepad")).is_none());
        assert!(match_fast_with_app("Right arrow", Some("notepad")).is_none());
        assert!(match_fast_with_app("Right Hello World", Some("chrome")).is_none());
    }

    #[test]
    fn fast_complete_partial_only_triggers_on_closed_commands() {
        assert!(is_fast_complete_partial("scroll down"));
        assert!(is_fast_complete_partial("Close tab"));
        assert!(is_fast_complete_partial("next tab"));
        assert!(is_fast_complete_partial("copy"));
        assert!(!is_fast_complete_partial("Write Hello"));
        assert!(!is_fast_complete_partial("Open Notepad"));
        assert!(!is_fast_complete_partial("Search YouTube"));
        assert!(!is_fast_complete_partial("Search YouTube for React tutorials"));
        assert!(!is_fast_complete_partial("close tab and"));
    }

    #[test]
    fn stage2_close_normalization_switch_and_calculator_ui_differentiation() {
        use ActionKind::*;
        // Close normalization handles app / application / window / please suffixes.
        for cmd in [
            "Close Calculator",
            "Close the Calculator app",
            "Close Calculator application please",
            "Close Calculator window",
            "Quit Calculator",
            "Exit Calculator app",
        ] {
            let a = match_fast(cmd).unwrap_or_else(|| panic!("expected close match for {cmd:?}"));
            assert_eq!(a.kind, CloseActive, "{cmd}");
            assert!(a.verify_exes.contains(&"calculatorapp"), "{cmd}");
        }

        // Contextual app switching.
        let prev = match_fast("return to the previous application").unwrap();
        assert_eq!(prev.kind, SwitchWindow);
        assert!(prev.verify_exes.is_empty());

        let np = match_fast("Return to Notepad").unwrap();
        assert_eq!(np.kind, SwitchWindow);
        assert_eq!(np.verify_exes, vec!["notepad"]);

        // Internal arithmetic vs Calculator UI interaction differentiation.
        assert!(match_fast("Calculate 25 multiplied by 8").is_none());
        assert_eq!(calculate("Calculate 25 multiplied by 8").as_deref(), Some("200"));

        let calc_active = match_fast_with_app("Calculate 25 multiplied by 8", Some("calculatorapp")).unwrap();
        assert_eq!(calc_active.kind, CalculatorInput);
        assert_eq!(calc_active.target, "25*8");

        let calc_explicit = match_fast("Calculate 25 multiplied by 8 using the actual Calculator UI").unwrap();
        assert_eq!(calc_explicit.kind, CalculatorInput);
        assert_eq!(calc_explicit.target, "25*8");
    }

    #[test]
    fn stage3_generic_uia_control_commands_route_locally() {
        assert_eq!(
            match_fast("Click Save").unwrap().kind,
            ActionKind::UiControl(UiControlOp::ClickNamed("Save".into()))
        );
        assert_eq!(
            match_fast("Select Harsh college").unwrap().kind,
            ActionKind::UiControl(UiControlOp::SelectNamed("Harsh college".into()))
        );
        assert_eq!(
            match_fast("Focus the search box").unwrap().kind,
            ActionKind::UiControl(UiControlOp::FocusField("search box".into()))
        );
        assert_eq!(
            match_fast("Search for React tutorials within the visible search field")
                .unwrap()
                .kind,
            ActionKind::UiControl(UiControlOp::TypeInField {
                field: "visible search field".into(),
                text: "React tutorials".into()
            })
        );
        assert_eq!(
            match_fast("Click the second result").unwrap().kind,
            ActionKind::UiControl(UiControlOp::ClickOrdinal {
                ordinal: 2,
                kind_hint: "result".into()
            })
        );
        assert_eq!(
            match_fast("Read the result").unwrap().kind,
            ActionKind::UiControl(UiControlOp::ReadResult)
        );
    }

    #[test]
    fn stage4_chrome_profile_and_browser_context_routes() {
        let p1 = match_fast("Select Chrome profile Harsh college").unwrap();
        assert_eq!(p1.kind, ActionKind::SelectChromeProfile);
        assert_eq!(p1.target, "Harsh college");

        let p2 = match_fast("Select profile Harshita").unwrap();
        assert_eq!(p2.kind, ActionKind::SelectChromeProfile);
        assert_eq!(p2.target, "Harshita");

        assert_eq!(
            match_fast("Select a video result").unwrap().kind,
            ActionKind::UiControl(UiControlOp::ClickOrdinal {
                ordinal: 1,
                kind_hint: "video".into()
            })
        );
        assert_eq!(
            match_fast("Click the second video result").unwrap().kind,
            ActionKind::UiControl(UiControlOp::ClickOrdinal {
                ordinal: 2,
                kind_hint: "video".into()
            })
        );
        assert_eq!(match_fast("a little more").unwrap().kind, ActionKind::ScrollMore);
        assert_eq!(
            match_fast("Pause the video").unwrap().kind,
            ActionKind::Media(MediaCommand::Pause)
        );

        // Site-aware YouTube search stays in YouTube's search bar rather than Google!
        assert_eq!(
            match_fast_with_context("Search for React tutorials", Some("chrome"), Some("youtube"))
                .unwrap()
                .kind,
            ActionKind::UiControl(UiControlOp::TypeInField {
                field: "search".into(),
                text: "React tutorials".into()
            })
        );
        // Outside YouTube, generic "Search for React tutorials" still opens Google search.
        assert_eq!(
            match_fast_with_context("Search for React tutorials", Some("chrome"), Some("other"))
                .unwrap()
                .kind,
            ActionKind::OpenUrl
        );
    }
}
