//! Cancellable, screenshot-free question answering. One supervised child per
//! attempt. The pipe carries the question so it never appears in process lists.
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::AssignProcessToJobObject;

use crate::app;

const CIRCUIT_OPEN_SECS: u64 = 30;
const CIRCUIT_FAILURE_THRESHOLD: u8 = 3;

#[derive(Default)]
struct BreakerState {
    failures: u8,
    open_until: Option<Instant>,
}

static BREAKERS: OnceLock<Mutex<HashMap<String, BreakerState>>> = OnceLock::new();

fn breakers() -> &'static Mutex<HashMap<String, BreakerState>> {
    BREAKERS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn vendor_of(spec: &str) -> &str {
    spec.split(':').next().unwrap_or("")
}

pub(crate) fn circuit_open(spec: &str) -> bool {
    let vendor = vendor_of(spec);
    if vendor.is_empty() {
        return false;
    }
    let Ok(mut map) = breakers().lock() else {
        return false;
    };
    if let Some(st) = map.get_mut(vendor)
        && let Some(until) = st.open_until
    {
        if Instant::now() < until {
            return true;
        }
        st.open_until = None;
        st.failures = 0;
    }
    false
}

pub(crate) fn record_provider_success(spec: &str) {
    let vendor = vendor_of(spec);
    if !vendor.is_empty()
        && let Ok(mut map) = breakers().lock()
    {
        map.remove(vendor);
    }
}

pub(crate) fn record_provider_failure(spec: &str, rate_limited: bool) {
    let vendor = vendor_of(spec);
    if vendor.is_empty() {
        return;
    }
    if let Ok(mut map) = breakers().lock() {
        let st = map.entry(vendor.to_string()).or_default();
        st.failures = st.failures.saturating_add(1);
        if rate_limited || st.failures >= CIRCUIT_FAILURE_THRESHOLD {
            st.open_until = Some(Instant::now() + Duration::from_secs(CIRCUIT_OPEN_SECS));
        }
    }
}

pub(super) const TTFT: Duration = Duration::from_secs(7);
pub(super) const TOTAL: Duration = Duration::from_secs(25);

/// The desktop path has a long-lived WebSocket. Only progress from the
/// provider may disarm its first-content deadline. Repeated labels, frame
/// updates and reasoning tokens never extend the total budget.
pub(super) struct DesktopDeadline {
    total: Instant,
    first: Option<Instant>,
    primary: bool,
    fallback_available: bool,
}

impl DesktopDeadline {
    pub fn new(now: Instant, fallback_available: bool) -> Self {
        Self {
            total: now + TOTAL,
            first: Some(now + TTFT),
            primary: false,
            fallback_available,
        }
    }

    pub fn observe(&mut self, stage: &str, now: Instant) -> Result<(), &'static str> {
        if now >= self.total {
            return Err("Brain request exceeded 25 seconds");
        }
        let expired = self.first.is_some_and(|deadline| now >= deadline);
        match stage {
            "provider_wait" if !self.primary && !expired => {
                self.first = Some(now + TTFT);
                self.primary = true;
            }
            "provider_fallback" if self.fallback_available => {
                self.first = Some(now + TTFT);
                self.primary = false;
                self.fallback_available = false;
            }
            "provider_first" if !expired => {
                self.first = None;
                self.primary = false;
            }
            _ if expired => {
                // Python changes routes at 7 s. Allow the next socket poll to
                // deliver that specific notification, never a late token.
                if stage.is_empty()
                    && self.primary
                    && self.fallback_available
                    && self.first.is_some_and(|t| now < t + Duration::from_millis(100))
                {
                    return Ok(());
                }
                return Err("No first token from the local brain within 7 seconds");
            }
            _ => {}
        }
        Ok(())
    }
}

#[test]
fn desktop_timeouts_cannot_be_renewed_by_activity() {
    let t = Instant::now();
    let mut guard = DesktopDeadline::new(t, true);
    guard.observe("provider_wait", t).unwrap();
    guard.observe("provider_wait", t + Duration::from_secs(6)).unwrap();
    assert!(guard.observe("provider_first", t + TTFT).is_err());
    guard.observe("provider_fallback", t + TTFT).unwrap();
    guard.observe("provider_first", t + Duration::from_secs(8)).unwrap();
    assert!(guard.observe("", t + TOTAL).is_err());
    let mut direct = DesktopDeadline::new(t, false);
    assert!(direct.observe("", t + TTFT).is_err());
}

enum Failure {
    Retry(&'static str),
    Stop(&'static str),
}

#[test]
fn circuit_breaker_opens_on_rate_limit_or_repeated_failures_and_resets_on_success() {
    let spec = "groq:openai/gpt-oss-20b";
    record_provider_success(spec);
    assert!(!circuit_open(spec));
    record_provider_failure(spec, false);
    record_provider_failure(spec, false);
    assert!(!circuit_open(spec));
    record_provider_failure(spec, false);
    assert!(circuit_open(spec));
    record_provider_success(spec);
    assert!(!circuit_open(spec));
    record_provider_failure("nvidia:test", true);
    assert!(circuit_open("nvidia:test"));
    record_provider_success("nvidia:test");
}

pub(super) fn answer_candidates(
    candidates: &[String],
    question: &str,
    free_tier_only: bool,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let deadline = Instant::now() + TOTAL;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (python, _) = app::brain_launch(
        &exe,
        candidates.first().map(String::as_str).unwrap_or(""),
        &|k| std::env::var(k).ok(),
        &|p| p.is_file(),
    )
    .ok_or("Text Q&A needs the ARGUS Python runtime")?;
    if candidates.is_empty() {
        return Err("No AI provider is configured for text reasoning".into());
    }
    let mut ordered: Vec<&str> = candidates.iter().map(String::as_str).filter(|m| !circuit_open(m)).collect();
    if ordered.is_empty() {
        ordered = candidates.iter().map(String::as_str).collect();
    }
    let mut last_err = "Text provider failed to respond".to_string();
    for route in ordered {
        if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err("Text Q&A cancelled or timed out".into());
        }
        match attempt(&python, route, question, free_tier_only, cancel, deadline) {
            Ok(text) => {
                record_provider_success(route);
                return Ok(text);
            }
            Err(Failure::Retry(err)) => {
                let rate_limited = err.contains("429") || err.contains("rate");
                record_provider_failure(route, rate_limited);
                last_err = err.to_string();
            }
            Err(Failure::Stop(err)) => {
                record_provider_failure(route, false);
                last_err = err.to_string();
            }
        }
    }
    Err(last_err)
}

pub(crate) fn probe_provider(model: &str, free_tier_only: bool) -> Value {
    let Ok(exe) = std::env::current_exe() else {
        return json!({"ok":false, "error":"Cannot locate executable"});
    };
    let Some((python, _)) = app::brain_launch(&exe, model, &|k| std::env::var(k).ok(), &|p| p.is_file()) else {
        return json!({"ok":false, "error":"ARGUS Python runtime not found"});
    };
    let mut cmd = Command::new(python);
    cmd.args(["-I", "-B", "-m", "freefall.fast_qa", "--probe"])
        .env("FREEFALL_FREE_TIER_ONLY", if free_tier_only { "1" } else { "0" })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000);
    super::app::configure_all_keys(&mut cmd);
    let Ok(mut child) = cmd.spawn() else {
        return json!({"ok":false, "error":"Could not start probe worker"});
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "{}", json!({"model":model}));
    }
    let out = child
        .stdout
        .take()
        .and_then(|s| BufReader::new(s).lines().next())
        .and_then(Result::ok)
        .and_then(|line| serde_json::from_str::<Value>(&line).ok())
        .unwrap_or_else(|| json!({"ok":false, "error":"Probe produced no response"}));
    let _ = child.kill();
    let _ = child.wait();
    out
}

fn attempt(
    python: &Path,
    model: &str,
    question: &str,
    free_tier_only: bool,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<String, Failure> {
    use Failure::{Retry, Stop};
    let first_by = Instant::now() + TTFT;
    let mut cmd = Command::new(python);
    cmd.args(["-I", "-B", "-m", "freefall.fast_qa"])
        .env_remove("FREEFALL_FALLBACK_PROVIDER")
        .env("FREEFALL_FREE_TIER_ONLY", if free_tier_only { "1" } else { "0" })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000);
    super::app::configure_all_keys(&mut cmd);
    let job = super::app::kill_on_close_job().map_err(|_| Stop("Cannot supervise text Q&A"))?;
    let Ok(mut child) = cmd.spawn() else {
        let _ = unsafe { CloseHandle(job) };
        return Err(Stop("Text Q&A worker could not start"));
    };
    let result = (|| {
        unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) }
            .map_err(|_| Stop("Cannot supervise text Q&A"))?;
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let Ok(event) = serde_json::from_str::<Value>(&line) else {
                    break;
                };
                if tx.send(event).is_err() {
                    break;
                }
            }
        });
        writeln!(stdin, "{}", json!({"model":model,"question":question}))
            .map_err(|_| Stop("Cannot submit question"))?;
        drop(stdin);
        let mut began = false;
        loop {
            if cancel.load(Ordering::Acquire) {
                return Err(Stop("Text Q&A cancelled"));
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(Stop("Text Q&A exceeded 25 seconds"));
            }
            if !began && now >= first_by {
                return Err(Retry("No first token within 7 seconds"));
            }
            let limit = if began { deadline } else { first_by.min(deadline) };
            let event = match rx.recv_timeout((limit - now).min(Duration::from_millis(15))) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return Err(Stop("Text Q&A worker stopped unexpectedly")),
            };
            if event["first"] == true {
                began = true;
            } else if let Some(answer) = event["answer"].as_str().filter(|s| !s.trim().is_empty()) {
                return Ok(answer.to_owned());
            } else if !began && (event["retry"] == true || event["status"].as_u64() == Some(429)) {
                if event["status"].as_u64() == Some(429) {
                    return Err(Retry("Provider rate-limited (HTTP 429)"));
                }
                return Err(Retry("Text provider unavailable or timed out"));
            } else if matches!(event["status"].as_u64(), Some(401 | 403)) {
                return Err(Stop("Check the model API key in Settings"));
            } else {
                return Err(Stop("Text provider failed to return a complete answer"));
            }
        }
    })();
    // Also terminates the interpreter behind a venv redirector.
    let _ = unsafe { CloseHandle(job) };
    let _ = child.kill();
    let _ = child.wait();
    result
}
