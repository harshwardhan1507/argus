//! Centralized finite-state machine, stale-event guard, timeout watchdog, and
//! per-command stage telemetry for Freefall Windows.
//!
//! Every user request (voice or typed) receives a unique monotonically increasing
//! `req_id`. Events from older requests are silently discarded so late AI or
//! status callbacks can never overwrite a newer request's state or leave the UI
//! stuck in `Reasoning` ("Thinking…").

use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    Idle,
    Initializing,
    Listening,
    Transcribing,
    Reasoning,
    Locating,
    Moving,
    Executing,
    Verifying,
    Speaking,
    Completed,
    Failed,
    Cancelled,
}

impl AgentState {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentState::Idle => "idle",
            AgentState::Initializing => "initializing",
            AgentState::Listening => "listening",
            AgentState::Transcribing => "transcribing",
            AgentState::Reasoning => "reasoning",
            AgentState::Locating => "locating",
            AgentState::Moving => "moving",
            AgentState::Executing => "executing",
            AgentState::Verifying => "verifying",
            AgentState::Speaking => "speaking",
            AgentState::Completed => "completed",
            AgentState::Failed => "failed",
            AgentState::Cancelled => "cancelled",
        }
    }

    pub fn default_label(self) -> &'static str {
        match self {
            AgentState::Idle => "Ready",
            AgentState::Initializing => "Starting…",
            AgentState::Listening => "Listening…",
            AgentState::Transcribing => "Transcribing…",
            AgentState::Reasoning => "Thinking…",
            AgentState::Locating => "Finding target…",
            AgentState::Moving => "Moving to target…",
            AgentState::Executing => "Executing…",
            AgentState::Verifying => "Checking result…",
            AgentState::Speaking => "Speaking…",
            AgentState::Completed => "Done",
            AgentState::Failed => "Failed",
            AgentState::Cancelled => "Ready",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            AgentState::Idle | AgentState::Completed | AgentState::Failed | AgentState::Cancelled
        )
    }

    pub fn is_active(self) -> bool {
        !self.is_terminal()
    }

    /// Maximum time a request may stay in this state before the watchdog
    /// transitions it to `Failed` so the UI can never remain stuck forever.
    pub fn timeout(self) -> Option<Duration> {
        match self {
            AgentState::Initializing => Some(Duration::from_secs(8)),
            AgentState::Listening => Some(Duration::from_secs(48)),
            AgentState::Transcribing => Some(Duration::from_secs(78)),
            AgentState::Reasoning => Some(Duration::from_secs(25)),
            AgentState::Locating => Some(Duration::from_secs(6)),
            AgentState::Moving => Some(Duration::from_secs(4)),
            AgentState::Executing => Some(Duration::from_secs(10)),
            AgentState::Verifying => Some(Duration::from_secs(8)),
            AgentState::Speaking => Some(Duration::from_secs(30)),
            AgentState::Idle | AgentState::Completed | AgentState::Failed | AgentState::Cancelled => None,
        }
    }
}

/// One completed stage timing inside a command record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageTiming {
    pub state: &'static str,
    pub duration_ms: u64,
}

/// Structured performance record for one command execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandRecord {
    pub req_id: u64,
    pub source: String,
    pub command: String,
    pub outcome: &'static str,
    pub total_ms: u64,
    pub stages: Vec<StageTiming>,
}

impl CommandRecord {
    pub fn to_json(&self) -> String {
        let esc = |s: &str| {
            let mut out = String::with_capacity(s.len());
            for ch in s.chars() {
                match ch {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out
        };
        let mut stages = String::from("[");
        for (i, st) in self.stages.iter().enumerate() {
            if i > 0 {
                stages.push(',');
            }
            stages.push_str(&format!(r#"{{"state":"{}","ms":{}}}"#, st.state, st.duration_ms));
        }
        stages.push(']');
        format!(
            r#"{{"req_id":{},"source":"{}","command":"{}","outcome":"{}","total_ms":{},"stages":{}}}"#,
            self.req_id,
            esc(&self.source),
            esc(&self.command),
            self.outcome,
            self.total_ms,
            stages
        )
    }
}

#[derive(Debug, Clone)]
struct ActiveTelemetry {
    req_id: u64,
    source: String,
    command: String,
    started_at: Instant,
    stage_started_at: Instant,
    stage_state: AgentState,
    stages: Vec<StageTiming>,
}

pub struct StateMachine {
    state: AgentState,
    label: String,
    req_id: u64,
    entered_at: Instant,
    timeout_override: Option<(Duration, &'static str)>,
    active_tel: Option<ActiveTelemetry>,
    records: VecDeque<CommandRecord>,
}

const MAX_RECORDS: usize = 40;

impl Default for StateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl StateMachine {
    pub fn new() -> Self {
        Self {
            state: AgentState::Idle,
            label: AgentState::Idle.default_label().into(),
            req_id: 0,
            entered_at: Instant::now(),
            timeout_override: None,
            active_tel: None,
            records: VecDeque::new(),
        }
    }

    pub fn state(&self) -> AgentState {
        self.state
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn req_id(&self) -> u64 {
        self.req_id
    }

    pub fn clear_records(&mut self) {
        self.records.clear();
    }

    pub fn records(&self) -> &VecDeque<CommandRecord> {
        &self.records
    }

    /// Start a new request (`voice` or `text`), superseding any older request.
    /// Any stale events carrying an older `req_id` will be ignored.
    pub fn begin(&mut self, source: &str, command: &str, initial: AgentState, label: Option<&str>) -> u64 {
        self.begin_at(source, command, initial, label, Instant::now())
    }

    pub fn begin_at(
        &mut self,
        source: &str,
        command: &str,
        initial: AgentState,
        label: Option<&str>,
        now: Instant,
    ) -> u64 {
        if self.active_tel.is_some() {
            self.finish_record("cancelled", now);
        }
        self.req_id += 1;
        let id = self.req_id;
        self.state = initial;
        self.label = label.unwrap_or_else(|| initial.default_label()).to_string();
        self.entered_at = now;
        self.timeout_override = None;
        self.active_tel = Some(ActiveTelemetry {
            req_id: id,
            source: source.to_string(),
            command: command.to_string(),
            started_at: now,
            stage_started_at: now,
            stage_state: initial,
            stages: Vec::new(),
        });
        id
    }

    /// Transition the current request (`req_id` must match the latest request).
    /// Returns `false` if the event is stale and was discarded.
    pub fn transition(&mut self, req_id: u64, next: AgentState, label: Option<&str>) -> bool {
        self.transition_at(req_id, next, label, Instant::now())
    }

    pub fn transition_at(&mut self, req_id: u64, next: AgentState, label: Option<&str>, now: Instant) -> bool {
        if req_id != self.req_id {
            return false;
        }
        if let Some(tel) = self.active_tel.as_mut() {
            let ms = now.saturating_duration_since(tel.stage_started_at).as_millis() as u64;
            tel.stages.push(StageTiming {
                state: tel.stage_state.as_str(),
                duration_ms: ms,
            });
            tel.stage_state = next;
            tel.stage_started_at = now;
        }
        self.state = next;
        self.label = label.unwrap_or_else(|| next.default_label()).to_string();
        self.entered_at = now;
        self.timeout_override = None;
        if next.is_terminal() {
            self.finish_record(next.as_str(), now);
        }
        true
    }

    /// Update the command label attached to the current request (e.g. once voice
    /// transcription finishes).
    pub fn set_command(&mut self, req_id: u64, command: &str) {
        if req_id == self.req_id
            && let Some(tel) = self.active_tel.as_mut()
        {
            tel.command = command.to_string();
        }
    }

    /// Cancel the active request immediately and invalidate all in-flight callbacks.
    pub fn cancel(&mut self, label: Option<&str>) -> u64 {
        self.cancel_at(label, Instant::now())
    }

    pub fn cancel_at(&mut self, label: Option<&str>, now: Instant) -> u64 {
        if self.active_tel.is_some() {
            self.finish_record("cancelled", now);
        }
        self.req_id += 1;
        self.state = AgentState::Cancelled;
        self.label = label.unwrap_or("Ready").to_string();
        self.entered_at = now;
        self.req_id
    }

    pub fn settle_idle(&mut self) {
        if self.state.is_terminal() {
            self.state = AgentState::Idle;
            self.label = AgentState::Idle.default_label().into();
            self.entered_at = Instant::now();
        }
    }

    /// Watchdog check: if the active state exceeded its timeout, transition to
    /// `Failed` and return the human-readable failure message.
    pub fn check_timeout(&mut self, now: Instant) -> Option<String> {
        let (remaining, message) = self.deadline(now)?;
        if !remaining.is_zero() {
            return None;
        }
        let id = self.req_id;
        self.transition_at(id, AgentState::Failed, Some(message), now);
        Some(message.into())
    }

    pub fn set_deadline(&mut self, limit: Duration, message: &'static str) {
        self.timeout_override = Some((limit, message));
        self.entered_at = Instant::now();
    }

    pub fn deadline(&self, now: Instant) -> Option<(Duration, &'static str)> {
        let limit = self.state.timeout()?;
        let (limit, message) = self.timeout_override.unwrap_or_else(|| {
            (
                limit,
                match self.state {
                    AgentState::Initializing => "Microphone initialization timed out",
                    AgentState::Listening => "Microphone capture did not finish",
                    AgentState::Transcribing => "Speech transcription worker timed out",
                    AgentState::Reasoning => "AI reasoning did not finish",
                    AgentState::Locating => "Desktop target lookup timed out",
                    AgentState::Moving => "Cursor animation timed out",
                    AgentState::Executing => "Desktop action execution timed out",
                    AgentState::Verifying => "Desktop action verification timed out",
                    AgentState::Speaking => "Text-to-speech timed out",
                    _ => unreachable!(),
                },
            )
        });
        Some((
            limit.saturating_sub(now.saturating_duration_since(self.entered_at)),
            message,
        ))
    }

    /// Compute `(median_ms, p95_ms)` over recent completed/failed commands.
    pub fn latency_summary(&self) -> (u64, u64) {
        let mut samples: Vec<u64> = self
            .records
            .iter()
            .filter(|r| r.outcome == "completed")
            .map(|r| r.total_ms)
            .collect();
        if samples.is_empty() {
            return (0, 0);
        }
        samples.sort_unstable();
        let median = samples[samples.len() / 2];
        let p95_idx = ((samples.len() as f64 * 0.95).ceil() as usize)
            .saturating_sub(1)
            .min(samples.len() - 1);
        (median, samples[p95_idx])
    }

    pub fn telemetry_json(&self) -> String {
        let (median, p95) = self.latency_summary();
        let mut items = String::from("[");
        for (i, rec) in self.records.iter().rev().take(20).enumerate() {
            if i > 0 {
                items.push(',');
            }
            items.push_str(&rec.to_json());
        }
        items.push(']');
        format!(
            r#"{{"state":"{}","label":{},"req_id":{},"median_ms":{},"p95_ms":{},"records":{}}}"#,
            self.state.as_str(),
            serde_json::to_string(&self.label).expect("serialize label"),
            self.req_id,
            median,
            p95,
            items
        )
    }

    fn finish_record(&mut self, outcome: &'static str, now: Instant) {
        if let Some(tel) = self.active_tel.take() {
            let total_ms = now.saturating_duration_since(tel.started_at).as_millis() as u64;
            self.records.push_back(CommandRecord {
                req_id: tel.req_id,
                source: tel.source,
                command: tel.command,
                outcome,
                total_ms,
                stages: tel.stages,
            });
            while self.records.len() > MAX_RECORDS {
                self.records.pop_front();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_events_from_old_requests_are_rejected() {
        let mut fsm = StateMachine::new();
        let r1 = fsm.begin("voice", "old task", AgentState::Reasoning, None);
        let r2 = fsm.begin("text", "open chrome", AgentState::Executing, Some("Opening Chrome…"));
        assert_ne!(r1, r2);
        assert!(!fsm.transition(r1, AgentState::Failed, Some("late error")));
        assert_eq!(fsm.state(), AgentState::Executing);
        assert_eq!(fsm.label(), "Opening Chrome…");
        assert!(fsm.transition(r2, AgentState::Completed, Some("Opened Chrome")));
        assert_eq!(fsm.state(), AgentState::Completed);
        assert_eq!(fsm.records().len(), 2);
        assert_eq!(fsm.records()[0].outcome, "cancelled");
        assert_eq!(fsm.records()[1].outcome, "completed");
    }

    #[test]
    fn watchdog_recovers_stuck_reasoning_state() {
        let mut fsm = StateMachine::new();
        let t0 = Instant::now();
        let _r = fsm.begin_at("voice", "complex task", AgentState::Reasoning, None, t0);
        assert!(fsm.check_timeout(t0 + Duration::from_secs(10)).is_none());
        let msg = fsm.check_timeout(t0 + Duration::from_secs(136)).unwrap();
        assert!(msg.contains("reasoning"));
        assert_eq!(fsm.state(), AgentState::Failed);
    }

    #[test]
    fn cancellation_invalidates_inflight_request() {
        let mut fsm = StateMachine::new();
        let r1 = fsm.begin("voice", "open notepad", AgentState::Listening, None);
        let _cancel = fsm.cancel(Some("Ready"));
        assert!(!fsm.transition(r1, AgentState::Reasoning, Some("Thinking…")));
        assert_eq!(fsm.state(), AgentState::Cancelled);
    }

    #[test]
    fn automatic_capture_end_starts_an_independent_transcription_budget() {
        let mut fsm = StateMachine::new();
        let start = Instant::now();
        let id = fsm.begin_at("voice", "", AgentState::Listening, None, start);
        let end = start + Duration::from_secs(44);
        assert!(fsm.check_timeout(end).is_none());
        assert!(fsm.transition_at(id, AgentState::Transcribing, None, end));
        assert!(fsm.check_timeout(end + Duration::from_secs(30)).is_none());
        assert_eq!(
            fsm.check_timeout(end + Duration::from_secs(79)).as_deref(),
            Some("Speech transcription worker timed out")
        );
    }

    #[test]
    fn latency_summary_reports_median_and_p95() {
        let mut fsm = StateMachine::new();
        let t0 = Instant::now();
        for ms in [100u64, 200, 300, 400, 1000] {
            let r = fsm.begin_at("text", "open chrome", AgentState::Executing, None, t0);
            fsm.transition_at(r, AgentState::Completed, None, t0 + Duration::from_millis(ms));
        }
        let (median, p95) = fsm.latency_summary();
        assert_eq!(median, 300);
        assert_eq!(p95, 1000);
    }
}
