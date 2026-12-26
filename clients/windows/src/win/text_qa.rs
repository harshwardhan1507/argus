//! Cancellable, screenshot-free question answering. One supervised child per
//! attempt. The pipe carries the question so it never appears in process lists.
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::AssignProcessToJobObject;

use crate::app;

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

pub(super) fn answer(model: &str, question: &str, cancel: &AtomicBool) -> Result<String, String> {
    let deadline = Instant::now() + TOTAL;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (python, _) = app::brain_launch(&exe, model, &|k| std::env::var(k).ok(), &|p| p.is_file())
        .ok_or("Text Q&A needs the ARGUS Python runtime")?;
    let fallback = super::app::fallback_model(model);
    let mut route = model;
    loop {
        if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err("Text Q&A cancelled or timed out".into());
        }
        match attempt(&python, route, question, cancel, deadline) {
            Ok(text) => return Ok(text),
            Err(Failure::Retry(_)) if !fallback.is_empty() && route != fallback => route = &fallback,
            Err(Failure::Stop(error) | Failure::Retry(error)) => return Err(error.into()),
        }
    }
}

fn attempt(
    python: &Path,
    model: &str,
    question: &str,
    cancel: &AtomicBool,
    deadline: Instant,
) -> Result<String, Failure> {
    use Failure::{Retry, Stop};
    let first_by = Instant::now() + TTFT;
    let mut cmd = Command::new(python);
    cmd.args(["-I", "-B", "-m", "freefall.fast_qa"])
        .env_remove("FREEFALL_FALLBACK_PROVIDER")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000);
    super::app::configure_key(&mut cmd, model);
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
            } else if !began && event["retry"] == true {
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
