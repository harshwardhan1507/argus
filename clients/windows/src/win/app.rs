//! The Windows shell of `freefall-app`:
//! - Hidden message/tray host window (`FreefallMain`)
//! - Sleek per-pixel alpha floating Arrow HUD (`FreefallArrow`) that pops up
//!   right next to your cursor when you press Ctrl+Space / Ctrl+Shift+Space
//! - Raycast-inspired Settings & Activity UI (`crate::settings_ui`) opened in
//!   an Edge app window (sharp at any DPI, no old-fashioned Win32 dialog box)
//! - Worker thread owning the brain session, WASAPI push-to-talk, local SAPI
//!   spoken replies, Guide ink overlay, and action confirmation pill.

#[path = "live_session.rs"]
mod live_session;

use std::cell::RefCell;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use freefall_client_core::owner;
use freefall_client_core::privacy::{self, CaptureScope, TargetBinding};
use freefall_client_core::protocol::{BrainEvent, Mode};
use freefall_client_core::safety::ConfirmPolicy;
use freefall_client_core::session::{Client, ClientConfig};
use freefall_client_core::transport::WsTransport;
use freefall_client_core::{consent, disclosure};
use windows::Win32::Foundation::{COLORREF, CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BeginPaint, CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, CreateBitmap, CreateCompatibleDC, CreateDIBSection, CreateFontW, CreatePen, CreateSolidBrush,
    DEFAULT_CHARSET, DEFAULT_GUI_FONT, DEFAULT_PITCH, DIB_RGB_COLORS, DeleteDC, DeleteObject, Ellipse, EndPaint,
    FF_DONTCARE, FW_SEMIBOLD, FillRect, GetDC, GetStockObject, HBRUSH, InvalidateRect, LineTo, MoveToEx, NULL_BRUSH,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, Rectangle, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    TRANSPARENT, TextOutW,
};
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, VK_CONTROL, VK_SPACE,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::app::{self, RequestUpdate, Settings, ToUi, ToWorker};
use crate::cursor_mask::{CURSOR_ALPHA, CURSOR_H, CURSOR_OUTLINE, CURSOR_TIP_X, CURSOR_TIP_Y, CURSOR_W};
use crate::fsm::{AgentState, CommandRecord, StateMachine};
use crate::jarvis::{self, ActionKind};
use crate::motion::{BezierTrajectory, MotionMetrics, Point2, window_ack_point};
use crate::router;
use crate::settings_ui::{self, SettingsServer, UiAction, UiSnapshot};
use crate::win::{self, desktop, voice};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Live microphone RMS energy pushed directly from WASAPI `record()` (zero LLM latency).
static MIC_LEVEL_BITS: AtomicU32 = AtomicU32::new(0);

fn set_mic_level(rms: f32) {
    MIC_LEVEL_BITS.store(rms.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
}

fn mic_level() -> f32 {
    f32::from_bits(MIC_LEVEL_BITS.load(Ordering::Relaxed))
}

const WM_WAKE: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;
const WM_UI_ACTION: u32 = WM_APP + 3;
const WM_FAST_EVENT: u32 = WM_APP + 4;
const WM_DOCK_ACTION: u32 = WM_APP + 5;

const ID_STATUS: i32 = 104;
const ID_COUNTDOWN: i32 = 105;
const ID_NOW: i32 = 201;
const ID_CANCEL: i32 = 202;
const ID_TRAY_TALK: usize = 301;
const ID_TRAY_SETTINGS: usize = 302;
const ID_TRAY_QUIT: usize = 303;

/// Sliding inactivity window for a persistent conversational session
/// started by a single press of `Ctrl+Shift+Space` or `"wake up"`.
const SESSION_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// Cooldowns between consecutive listening cycles so terminal events never
/// spin-loop the microphone or reasoning engine.
const POST_COMPLETE_COOLDOWN: Duration = Duration::from_millis(180);
const POST_ERROR_COOLDOWN: Duration = Duration::from_secs(1);
const POST_REPEATED_ERROR_COOLDOWN: Duration = Duration::from_secs(3);
const POST_IDLE_COOLDOWN: Duration = Duration::from_millis(450);
/// End the persistent session automatically after this many consecutive fatal failures
/// (e.g. microphone/IPC crashes), or more consecutive recoverable failures.
const MAX_CONSECUTIVE_FAILURES: u8 = 2;
const MAX_CONSECUTIVE_RECOVERABLE_FAILURES: u8 = 6;

const TIMER_TALK: usize = 1;
const TIMER_COUNTDOWN: usize = 2;
const TIMER_ARROW_HIDE: usize = 3;
const TIMER_ARROW_ANIM: usize = 4;
const TIMER_WATCHDOG: usize = 5;
const TIMER_WAVE: usize = 6;
const TIMER_HIGHLIGHT_HIDE: usize = 7;
const HOTKEY_TALK: i32 = 1;
const KEY: COLORREF = COLORREF(0x00FF00FF); // magenta: transparent in overlay/ink

/// Background fast-action events tagged with `req_id` so stale updates are dropped.
enum FastEvent {
    Target {
        req_id: u64,
        target: desktop::Target,
        kind: ActionKind,
    },
    Answer {
        req_id: u64,
        result: Result<String, String>,
    },
    State {
        req_id: u64,
        state: AgentState,
        label: String,
        tone: ArrowTone,
    },
    MoveToWindow {
        req_id: u64,
        bounds: [i32; 4],
        label: String,
        tone: ArrowTone,
        final_state: AgentState,
        hide_after_ms: u32,
        log: String,
    },
    Finish {
        req_id: u64,
        state: AgentState,
        label: String,
        tone: ArrowTone,
        hide_after_ms: u32,
        log: String,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArrowTone {
    Idle,
    Listening,
    Thinking,
    Error,
}

struct Talk {
    started_at: Instant,
    saw_release_before_hold: bool,
    finish: Sender<voice::Pointer>,
}

/// Window thread state.
struct Ui {
    main: HWND,
    arrow: HWND,
    highlight: HWND,
    overlay: HWND,
    ink: HWND,
    inks: Vec<app::Ink>,
    confirm: HWND,
    worker: Sender<ToWorker>,
    from_worker: Receiver<ToUi>,
    actions: Receiver<UiAction>,
    fast_rx: Receiver<FastEvent>,
    fast_tx: Sender<FastEvent>,
    server: Arc<SettingsServer>,
    settings: Settings,
    talk_keys: String,
    talking: Option<Talk>,
    request_cancel: Arc<AtomicBool>,
    escape_stops: u64,
    escape_presses: u64,
    voice_event: Value,
    streaming: super::streaming::StreamWorker,
    voice_test: VoiceTest,
    auto_paused: bool,
    /// When `Some(deadline)`, ARGUS keeps a persistent conversational session
    /// open and automatically re-arms listening after each completed task
    /// until the deadline expires or the user ends the session.
    session_until: Option<Instant>,
    /// Bounded circuit breaker: pauses the persistent session after repeated failures.
    consecutive_failures: u8,
    listen_after: Instant,
    speech_pending: usize,
    voice_pointer: voice::Pointer,
    active_req: u64,
    front: Option<isize>,
    session: desktop::Session,
    queue: VecDeque<String>,
    voice: mpsc::SyncSender<super::speaker::Speech>,
    speech_cancel: Arc<AtomicBool>,
    playback: Arc<std::sync::Mutex<()>>,
    post: Arc<dyn Fn(ToUi) + Send + Sync>,
    pending: Option<(Sender<bool>, Instant)>,
    /// Foreground HWND captured right before `FreefallConfirm` is shown.
    /// If focus shifts away while the dialog is open, approval is aborted so
    /// pending keyboard input can never land in a different application.
    confirm_origin_hwnd: Option<isize>,
    confirm_is_global: bool,
    point: Option<([f64; 2], String)>,
    arrow_text: String,
    arrow_tone: ArrowTone,
    arrow_pos: Point2,
    arrow_vel: Point2,
    arrow_traj: Option<BezierTrajectory>,
    motion_metrics: VecDeque<MotionMetrics>,
    wave_phase: f32,
    curve_variant: u64,
    fsm: StateMachine,
    last_written_rec: u64,
    status: String,
    history: Vec<String>,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn with_ui<R>(f: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    UI.with(|u| u.try_borrow_mut().ok().and_then(|mut ui| ui.as_mut().map(f)))
}

fn settings_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("APPDATA")?)
            .join("ARGUS")
            .join("app.txt"),
    )
}

fn legacy_settings_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("APPDATA")?)
            .join("Freefall")
            .join("app.txt"),
    )
}

fn load_settings() -> Settings {
    // Non-destructive migration fallback: older ARGUS builds shared Freefall's
    // AppData path and UpgradeCode, so they cannot be distinguished from an
    // upstream Freefall install. Read the legacy file only until ARGUS saves
    // its own settings file; never modify or delete the legacy file.
    let path = settings_path().filter(|p| p.exists()).or_else(legacy_settings_path);
    path.and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| Settings::parse(&t))
        .unwrap_or_default()
}

fn save_settings(s: &Settings) -> Result<(), String> {
    let p = settings_path().ok_or("Could not locate the ARGUS settings folder")?;
    let folder = p.parent().ok_or("Invalid settings path")?;
    std::fs::create_dir_all(folder).map_err(|_| "Could not create the ARGUS settings folder")?;
    let temp = p.with_extension("txt.tmp");
    std::fs::write(&temp, s.format())
        .and_then(|_| std::fs::rename(&temp, &p))
        .map_err(|_| "Could not save app.txt. Check folder permissions and available space.".into())
}

fn append_telemetry(ui: &mut Ui) {
    let Some(last) = ui.fsm.records().back() else { return };
    if last.req_id <= ui.last_written_rec {
        return;
    }
    ui.last_written_rec = last.req_id;
    append_log(&command_log_record(last));
}

fn command_log_record(record: &CommandRecord) -> Value {
    let source = match record.source.as_str() {
        "text" => "text",
        "voice" => "voice",
        "voice_test" => "voice_test",
        _ => "other",
    };
    let stages: Vec<_> = record
        .stages
        .iter()
        .map(|stage| json!({"state": stage.state, "ms": stage.duration_ms}))
        .collect();
    json!({
        "req_id": record.req_id,
        "source": source,
        "outcome": record.outcome,
        "total_ms": record.total_ms,
        "stages": stages,
    })
}

fn voice_log_record(event: &Value, req_id: u64, state: AgentState, time_ms: u64) -> Value {
    let kind = event["event"].as_str().unwrap_or_default();
    let kind = match kind {
        "action_execution"
        | "brain_reply"
        | "cancelled"
        | "capture_finished"
        | "completed"
        | "error"
        | "first_audio_frame"
        | "intent_recognized"
        | "listen_idle"
        | "microphone_detected"
        | "microphone_initializing"
        | "playback_finished"
        | "playback_started"
        | "recognition_failed"
        | "recognition_ready"
        | "recognition_started"
        | "recording_ended"
        | "recording_started"
        | "speech_onset"
        | "transcript"
        | "tts_error"
        | "tts_fallback"
        | "tts_ready"
        | "vad_test_finished"
        | "wake_accepted"
        | "wake_ready" => kind,
        _ if kind == state.as_str() => state.as_str(),
        _ => "other",
    };
    let mut record = json!({"event": kind, "req_id": req_id, "state": state.as_str(), "time_ms": time_ms});
    for field in ["final_stt_ms", "first_audio_ms", "sapi_submit_ms", "tts_init_ms"] {
        if let Some(value) = event[field].as_u64() {
            record[field] = json!(value);
        }
    }
    if kind == "intent_recognized"
        && let Some(intent) = event["intent"].as_str()
    {
        record["intent"] = json!(intent);
    }
    if kind == "transcript"
        && let Some(text) = event["text"].as_str()
    {
        record["word_count"] = json!(text.split_whitespace().count());
    }
    if kind == "error"
        && let Some(msg) = event["message"].as_str()
    {
        record["error_category"] = json!(classify_error(msg));
    }
    json!({"voice": record})
}

#[cfg(test)]
mod telemetry_tests {
    use super::*;

    #[test]
    fn persisted_command_keeps_timings_without_command_text() {
        let record = CommandRecord {
            req_id: 1,
            source: "voice".into(),
            command: "private command".into(),
            outcome: "completed",
            total_ms: 42,
            stages: vec![crate::fsm::StageTiming {
                state: "reasoning",
                duration_ms: 42,
            }],
        };
        assert_eq!(
            command_log_record(&record),
            json!({"req_id": 1, "source": "voice", "outcome": "completed", "total_ms": 42,
                "stages": [{"state": "reasoning", "ms": 42}]}),
        );
    }

    #[test]
    fn persisted_voice_event_accepts_only_known_events_and_numeric_timings() {
        let event = json!({"event": "transcript", "text": "private transcript", "reply": "private reply",
            "message": "private path", "result": "private result", "provider": "custom config",
            "final_stt_ms": 12, "first_audio_ms": "unexpected text"});
        assert_eq!(
            voice_log_record(&event, 1, AgentState::Transcribing, 123),
            json!({"voice": {"event": "transcript", "req_id": 1, "state": "transcribing",
                "time_ms": 123, "final_stt_ms": 12, "word_count": 2}}),
        );
        let unknown = json!({"event": "unexpected text"});
        assert_eq!(
            voice_log_record(&unknown, 1, AgentState::Idle, 123)["voice"]["event"],
            "other"
        );
    }
}

fn append_log(record: &Value) {
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        let path = PathBuf::from(dir).join("ARGUS").join("telemetry.jsonl");
        let _ = path.parent().map(std::fs::create_dir_all);
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{record}");
        }
    }
}

fn telemetry_with_motion(ui: &Ui) -> String {
    let base = ui.fsm.telemetry_json();
    let mut motion = String::from("[");
    for (i, m) in ui.motion_metrics.iter().rev().take(15).enumerate() {
        if i > 0 {
            motion.push(',');
        }
        motion.push_str(&m.to_json());
    }
    motion.push(']');
    if let Some(stripped) = base.strip_suffix('}') {
        format!(r#"{stripped},"motion":{motion}}}"#)
    } else {
        base
    }
}

fn sync_server(ui: &mut Ui) {
    append_telemetry(ui);
    let accent = match ui.arrow_tone {
        ArrowTone::Idle => win::dock_host::DockAccent::Idle,
        ArrowTone::Listening => win::dock_host::DockAccent::Listening,
        ArrowTone::Thinking => win::dock_host::DockAccent::Working,
        ArrowTone::Error => win::dock_host::DockAccent::Danger,
    };
    let level = mic_level();
    win::dock_host::set_dock_accent(accent, &ui.settings.isle_theme, ui.settings.smoke_opacity);
    win::dock_host::set_dock_mic_level(level);
    let status = ui.status.clone();
    let state = ui.fsm.state().as_str().to_string();
    let talk_keys = ui.talk_keys.clone();
    let talking = ui.talking.is_some();
    let settings = ui.settings.clone();
    let history = ui.history.clone();
    let telemetry_json = telemetry_with_motion(ui);
    let mut voice = ui.voice_event.clone();
    voice["dock"] = json!(match ui.arrow_tone {
        ArrowTone::Idle => "idle",
        ArrowTone::Listening => "listening",
        ArrowTone::Thinking => "working",
        ArrowTone::Error => "error",
    });
    voice["queued"] = json!(ui.queue.len());
    if let Some((remaining, timeout)) = ui.fsm.deadline(Instant::now()) {
        voice["timeout"] = json!(timeout);
        voice["remaining_ms"] = json!(remaining.as_millis() as u64);
    }
    ui.server.update(|s| {
        s.status = status;
        s.state = state;
        s.talk_keys = talk_keys;
        s.talking = talking;
        s.mic_level = level;
        s.settings = settings;
        s.history = history;
        s.telemetry_json = telemetry_json;
        s.voice = voice;
    });
}

fn push_log(ui: &mut Ui, line: String) {
    if line.is_empty() {
        return;
    }
    ui.history.push(line);
    if ui.history.len() > 200 {
        let drain = ui.history.len() - 200;
        ui.history.drain(..drain);
    }
    sync_server(ui);
}

fn set_status(ui: &mut Ui, text: &str, tone: ArrowTone, show_ms: Option<u32>) {
    unsafe {
        let _ = KillTimer(Some(ui.main), TIMER_ARROW_HIDE);
        if let Some(ms) = show_ms {
            SetTimer(Some(ui.main), TIMER_ARROW_HIDE, ms, None);
        }
    }
    ui.status = text.to_string();
    ui.arrow_text = text.to_string();
    ui.arrow_tone = tone;
    // The right-edge dock already reflects Idle/Listening/Thinking/Error states.
    // Only show the floating `FreefallArrow` cursor when there is an actual click/point target.
    sync_server(ui);
}

// ------------------------------------------------------------ Credential Manager

fn credential_target(env: &str) -> HSTRING {
    HSTRING::from(format!("{}{env}", app::CREDENTIAL_PREFIX))
}

fn cred_read_target(target: &HSTRING) -> Option<String> {
    let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        CredReadW(target, CRED_TYPE_GENERIC, None, &mut cred).ok()?;
        let c = &*cred;
        let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
        let key = String::from_utf8(bytes.to_vec()).ok();
        CredFree(cred as *const _);
        key.map(|k| k.trim().to_string()).filter(|k| !k.is_empty())
    }
}

fn read_registry_env(root: HKEY, subkey: PCWSTR, name: &str) -> Option<String> {
    let wname = HSTRING::from(name);
    let mut bytes = 0u32;
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    // SAFETY: read-only query of Windows user/machine Environment registry keys.
    unsafe {
        if RegGetValueW(root, subkey, PCWSTR(wname.as_ptr()), flags, None, None, Some(&mut bytes)).0 != 0
            || !(2..=16384).contains(&bytes)
        {
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
        if RegGetValueW(
            root,
            subkey,
            PCWSTR(wname.as_ptr()),
            flags,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
        .0 != 0
        {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let val = String::from_utf16_lossy(&buf[..len]).trim().to_string();
        (!val.is_empty()).then_some(val)
    }
}

/// Read an API key across all Windows persistence locations without logging secrets:
/// 1) Windows Credential Manager (`ARGUS:<ENV>`, then legacy `Freefall:<ENV>`)
/// 2) Current process environment (`std::env::var`)
/// 3) Windows Registry user environment (`HKCU\Environment` from `setx`)
/// 4) Windows Registry system environment (`HKLM\...\Environment`)
pub fn read_key(env: &str) -> Option<String> {
    if std::env::var("ARGUS_DISABLE_AI").ok().as_deref() == Some("1") {
        return None;
    }
    cred_read_target(&credential_target(env))
        .or_else(|| cred_read_target(&HSTRING::from(format!("Freefall:{env}"))))
        .or_else(|| std::env::var(env).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
        .or_else(|| read_registry_env(HKEY_CURRENT_USER, w!("Environment"), env))
        .or_else(|| {
            read_registry_env(
                HKEY_LOCAL_MACHINE,
                w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment"),
                env,
            )
        })
}

fn write_key(env: &str, key: &str) -> Result<(), String> {
    let target = credential_target(env);
    let mut blob = key.as_bytes().to_vec();
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: windows::core::PWSTR(target.as_ptr() as *mut u16),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    unsafe { CredWriteW(&cred, 0) }.map_err(|e| format!("Credential Manager: {e}"))
}

// ------------------------------------------------------------------- the brain

fn brain_up(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
}

struct Brain {
    child: Child,
    job: HANDLE,
    token: String,
    port: u16,
}

impl Brain {
    fn exited(&mut self) -> bool {
        self.child.try_wait().map(|s| s.is_some()).unwrap_or(true)
    }
}

impl Drop for Brain {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.job);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(super) fn kill_on_close_job() -> Result<HANDLE, String> {
    unsafe {
        let job = CreateJobObjectW(None, None).map_err(|e| format!("brain job: {e}"))?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if let Err(e) = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const std::ffi::c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) {
            let _ = CloseHandle(job);
            return Err(format!("brain job: {e}"));
        }
        Ok(job)
    }
}

pub(super) fn fallback_model_for(settings: &Settings, primary: &str) -> String {
    if let Ok(explicit) = std::env::var("FREEFALL_FALLBACK_PROVIDER") {
        let e = explicit.trim().to_string();
        if e.is_empty() || provider_ready(&e, settings.free_tier_only).is_ok() {
            return e;
        }
    }
    if !settings.fallback_model.trim().is_empty()
        && settings.fallback_model.trim() != primary
        && provider_ready(settings.fallback_model.trim(), settings.free_tier_only).is_ok()
    {
        return settings.fallback_model.trim().to_string();
    }
    if primary.starts_with("fake:") || primary.starts_with("ollama:") {
        return String::new();
    }
    for cand in [
        app::DEFAULT_FALLBACK_MODEL,
        app::DEFAULT_ADVANCED_TEXT_MODEL,
        app::DEFAULT_FAST_MODEL,
        app::DEFAULT_MODEL,
    ] {
        if cand != primary && provider_ready(cand, settings.free_tier_only).is_ok() {
            return cand.to_string();
        }
    }
    String::new()
}

pub(super) fn provider_ready(spec: &str, free_tier_only: bool) -> Result<(), String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("No model configured".into());
    }
    if free_tier_only && !app::is_free_tier_model(spec) {
        return Err(format!(
            "Model '{spec}' is blocked because Free-tier-only mode is enabled."
        ));
    }
    if let Some(env) = app::key_env(spec)
        && read_key(env).is_none()
    {
        return Err(format!(
            "No API key is configured for '{spec}' ({env}). Configure NVIDIA NIM, Groq, or OpenRouter first."
        ));
    }
    Ok(())
}

pub(super) fn resolve_text_candidates(settings: &Settings) -> Result<Vec<String>, String> {
    let mut cands = Vec::new();
    let mut push_if_ready = |spec: &str| {
        let s = spec.trim();
        if !s.is_empty() && !cands.iter().any(|x: &String| x == s) && provider_ready(s, settings.free_tier_only).is_ok()
        {
            cands.push(s.to_string());
        }
    };
    push_if_ready(&settings.fast_model);
    push_if_ready(app::DEFAULT_FAST_MODEL);
    push_if_ready(app::DEFAULT_ADVANCED_TEXT_MODEL);
    push_if_ready(&settings.fallback_model);
    push_if_ready("openrouter:nvidia/nemotron-3.5-lightning:free");
    push_if_ready(&settings.model);
    push_if_ready(app::DEFAULT_MODEL);
    if cands.is_empty() {
        return Err(
            "AI reasoning is unavailable because no AI provider API key is configured (Groq, NVIDIA NIM, or OpenRouter). Local commands still work."
                .into(),
        );
    }
    Ok(cands)
}

pub(super) fn resolve_desktop_model(settings: &Settings) -> Result<(String, String), String> {
    let mut primary = String::new();
    for cand in [
        settings.model.as_str(),
        settings.fallback_model.as_str(),
        app::DEFAULT_MODEL,
        "openrouter:nvidia/nemotron-3.5-super-vl:free",
        "groq:qwen/qwen3.8-27b",
    ] {
        let c = cand.trim();
        if !c.is_empty() && provider_ready(c, settings.free_tier_only).is_ok() {
            primary = c.to_string();
            break;
        }
    }
    if primary.is_empty() {
        return Err(
            "AI reasoning is unavailable because no API key is configured for the selected AI provider. Check NVIDIA NIM, Groq, or OpenRouter. Local commands remain available."
                .into(),
        );
    }
    let fallback = fallback_model_for(settings, &primary);
    Ok((primary, fallback))
}

pub(super) fn configure_all_keys(cmd: &mut Command) {
    for &env in app::PROVIDER_KEY_ENVS {
        if let Some(key) = read_key(env) {
            cmd.env(env, key.trim());
        }
    }
}

fn ensure_brain(model: &str, fallback: &str, free_tier_only: bool, port: u16) -> Result<Brain, String> {
    if brain_up(port) {
        return Err(format!(
            "Port {port} is already in use. Close the other ARGUS or Freefall brain and retry."
        ));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (python, args) = app::brain_launch(&exe, model, &|k| std::env::var(k).ok(), &|p| p.exists())
        .ok_or("No brain found. Install ARGUS or set FREEFALL_PYTHON to a Python with the brain.")?;
    use std::os::windows::process::CommandExt;
    let token = owner::random_hex()?;
    let mut cmd = Command::new(&python);
    cmd.args(args);
    cmd.args(["--port", &port.to_string(), "--only-named-hosted"]);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd.env(owner::TOKEN_ENV, &token);
    // The app owns microphone capture and sends only the recognized text to this brain.
    cmd.env("FREEFALL_STT", "off");
    cmd.env("FREEFALL_FREE_TIER_ONLY", if free_tier_only { "1" } else { "0" });
    if router::gemini_spec(model, "gemini-live") {
        cmd.env(
            "FREEFALL_GEMINI_BASE_URL",
            "https://generativelanguage.googleapis.com/v1beta",
        );
    }
    configure_all_keys(&mut cmd);
    // Keep the child's permitted routes identical to the consent disclosure.
    cmd.env("FREEFALL_FALLBACK_PROVIDER", fallback);
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let job = kill_on_close_job()?;
    let child = match cmd.creation_flags(CREATE_NO_WINDOW).spawn() {
        Ok(c) => c,
        Err(e) => {
            unsafe {
                let _ = CloseHandle(job);
            }
            return Err(format!("brain: {e}"));
        }
    };
    let mut brain = Brain {
        child,
        job,
        token,
        port,
    };
    use std::os::windows::io::AsRawHandle;
    unsafe { AssignProcessToJobObject(job, HANDLE(brain.child.as_raw_handle())) }
        .map_err(|e| format!("brain job: {e}"))?;
    let deadline = Instant::now() + super::text_qa::TTFT;
    while Instant::now() < deadline {
        if brain_up(port) {
            return Ok(brain);
        }
        if let Ok(Some(status)) = brain.child.try_wait() {
            return Err(format!("The brain stopped at start ({status})."));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err("The brain did not start within 7 s.".into())
}

fn brain_port(primary: bool) -> Result<u16, String> {
    if primary {
        return Ok(app::BRAIN_PORT);
    }
    TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .and_then(|listener| listener.local_addr())
        .map(|address| address.port())
        .map_err(|e| format!("Could not allocate a loopback brain port: {e}"))
}

// ------------------------------------------------------------------ the worker

const NO_TARGET_APP_ERR: &str = "no_target_app: focus the app you want ARGUS to work in, or set a Private app.";

fn resolve_target_with(
    s: &Settings,
    front: Option<isize>,
    find_named: impl FnOnce(&str) -> Result<TargetBinding, String>,
    resolve_front: impl FnOnce(isize) -> Result<(TargetBinding, String), String>,
) -> Result<Option<(TargetBinding, String)>, String> {
    match app::choose_target(s, front) {
        app::TargetChoice::None => Ok(None),
        app::TargetChoice::Named(name) => Ok(Some((find_named(&name)?, name))),
        app::TargetChoice::Front(hwnd) => Ok(Some(resolve_front(hwnd)?)),
        app::TargetChoice::Missing => Err(NO_TARGET_APP_ERR.to_string()),
    }
}

fn resolve_front_with(
    hwnd: isize,
    self_pid: u32,
    is_alive: impl FnOnce(isize) -> bool,
    owner_of: impl FnOnce(isize) -> u32,
    start_time: impl FnOnce(u32) -> Option<u64>,
    image_path: impl FnOnce(u32) -> Option<String>,
) -> Result<(TargetBinding, String), String> {
    if hwnd == 0 || !is_alive(hwnd) {
        return Err(NO_TARGET_APP_ERR.to_string());
    }
    let pid = owner_of(hwnd);
    if pid == 0 || pid == self_pid {
        return Err(NO_TARGET_APP_ERR.to_string());
    }
    let Some(start_time) = start_time(pid) else {
        return Err(NO_TARGET_APP_ERR.to_string());
    };
    let name = image_path(pid)
        .map(|p| app::app_name(&p))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "foreground app".to_string());
    Ok((TargetBinding { pid, start_time }, name))
}

fn resolve_front_target(raw: isize) -> Result<(TargetBinding, String), String> {
    resolve_front_with(
        raw,
        std::process::id(),
        |h| unsafe { IsWindow(Some(win::probe::hwnd(h))).as_bool() },
        |h| win::probe::owner_of(win::probe::hwnd(h)).0,
        win::probe::start_time,
        win::probe::image_path,
    )
}

/// Bind Background mode to the explicit Private app or the remembered
/// foreground window; Dry-run / Guide / Drive without a Private app share
/// the full screen.
fn resolve_target(s: &Settings, front: Option<isize>) -> Result<Option<(TargetBinding, String)>, String> {
    resolve_target_with(s, front, win::find_target, resolve_front_target)
}

#[cfg(test)]
mod target_tests {
    use super::*;

    fn binding(pid: u32, start_time: u64) -> TargetBinding {
        TargetBinding { pid, start_time }
    }

    #[test]
    fn confirm_aborts_if_target_hwnd_drifted_or_disappeared() {
        assert!(confirm_target_still_valid(Some(101), Some(101)));
        assert!(!confirm_target_still_valid(Some(101), Some(202)));
        assert!(!confirm_target_still_valid(Some(101), None));
        assert!(!confirm_target_still_valid(None, Some(202)));
        assert!(!confirm_target_still_valid(Some(0), Some(0)));
    }

    #[test]
    fn resolve_target_prefers_private_then_front_then_errors_or_none() {
        // Explicit Private app wins even when a foreground window is present.
        let mut s = Settings {
            mode: Mode::Background,
            private: " notepad ".into(),
            ..Settings::default()
        };
        let got = resolve_target_with(
            &s,
            Some(42),
            |name| {
                assert_eq!(name, "notepad");
                Ok(binding(10, 100))
            },
            |_| panic!("front resolver must not run when Private app is set"),
        )
        .unwrap();
        assert_eq!(got, Some((binding(10, 100), "notepad".into())));

        // Without Private app, Background mode resolves the remembered foreground window.
        s.private.clear();
        let got = resolve_target_with(
            &s,
            Some(42),
            |_| panic!("named resolver must not run without Private app"),
            |hwnd| {
                assert_eq!(hwnd, 42);
                Ok((binding(20, 200), "Code".into()))
            },
        )
        .unwrap();
        assert_eq!(got, Some((binding(20, 200), "Code".into())));

        // Without Private app or foreground window, Background mode fails with no_target_app.
        let err = resolve_target_with(
            &s,
            None,
            |_| panic!("named resolver must not run"),
            |_| panic!("front resolver must not run"),
        )
        .unwrap_err();
        assert!(err.starts_with("no_target_app: "), "{err}");

        // Other modes without a Private app share the full screen (None).
        for mode in [Mode::DryRun, Mode::Guide, Mode::Drive] {
            s.mode = mode;
            let got = resolve_target_with(
                &s,
                Some(42),
                |_| panic!("named resolver must not run"),
                |_| panic!("front resolver must not run"),
            )
            .unwrap();
            assert_eq!(got, None, "{mode:?}");
        }
    }

    #[test]
    fn resolve_front_validates_alive_owner_and_excludes_self() {
        let ok = resolve_front_with(
            99,
            1000,
            |_| true,
            |_| 2000,
            |pid| (pid == 2000).then_some(777),
            |_| Some(r"C:\Windows\System32\notepad.exe".into()),
        )
        .unwrap();
        assert_eq!(ok, (binding(2000, 777), "notepad".into()));

        // Fallback name when image path cannot be read or is empty.
        let fallback = resolve_front_with(99, 1000, |_| true, |_| 2000, |_| Some(777), |_| None).unwrap();
        assert_eq!(fallback, (binding(2000, 777), "foreground app".into()));

        // Reject null hwnd, dead window, zero pid, own process, and exited process.
        for (hwnd, alive, pid, start) in [
            (0, true, 2000, Some(1)),
            (99, false, 2000, Some(1)),
            (99, true, 0, Some(1)),
            (99, true, 1000, Some(1)),
            (99, true, 2000, None),
        ] {
            let err = resolve_front_with(hwnd, 1000, |_| alive, |_| pid, |_| start, |_| None).unwrap_err();
            assert!(
                err.starts_with("no_target_app: "),
                "hwnd={hwnd} alive={alive} pid={pid} start={start:?} -> {err}"
            );
        }
    }
}

fn worker(rx: Receiver<ToWorker>, ui: impl Fn(ToUi) + Clone + Send + Sync + 'static, mut settings: Settings) {
    if let Err(e) = win::init() {
        return ui(ToUi::Line(e));
    }
    let monitor = match win::monitor::Monitor::start() {
        Ok(m) => std::rc::Rc::new(m),
        Err(e) => {
            return ui(ToUi::Line(format!(
                "Esc twice is not available ({e}), so nothing runs."
            )));
        }
    };
    let mut brains: HashMap<String, Brain> = HashMap::new();
    let mut client: Option<Client<WsTransport>> = None;
    let mut client_model = String::new();
    let mut active: Option<(u64, Arc<AtomicBool>)> = None;
    let mut provider_deadline: Option<super::text_qa::DesktopDeadline> = None;
    let mut warmup = false;
    let scope = std::rc::Rc::new(RefCell::new((0, Arc::new(AtomicBool::new(false)))));
    let mut bound = None;
    let mut task_id: Option<Value> = None;
    let mut front: Option<isize> = None;
    let mut last_frame = Instant::now();

    let update = |id, update| ui(ToUi::Request { id, update });

    let connect = |settings: &Settings,
                   model: &str,
                   brains: &mut HashMap<String, Brain>,
                   target: Option<&(TargetBinding, String)>,
                   id: u64,
                   cancel: &Arc<AtomicBool>,
                   live: bool|
     -> Result<Client<WsTransport>, String> {
        if brains.get_mut(model).is_none_or(Brain::exited) {
            brains.remove(model);
            update(id, RequestUpdate::Stage("brain_starting"));
            let fb = fallback_model_for(settings, model);
            brains.insert(
                model.into(),
                ensure_brain(model, &fb, settings.free_tier_only, brain_port(model == settings.model)?)?,
            );
        }
        let brain = &brains[model];
        let mut cfg = ClientConfig::new(crate::CLIENT_NAME);
        cfg.mode = if live { Mode::DryRun } else { settings.mode };
        cfg.drive_consent = !live && settings.drive_allowed && settings.mode == Mode::Drive;
        cfg.ax_foreground = !live && settings.mode == Mode::Drive && target.is_none();
        cfg.confirm = ConfirmPolicy::Ask;
        // Autonomous/Turbo mode skips routine brain confirmations while keeping
        // always_ask (passwords, payments, signatures) and hard deny rules active.
        cfg.confirmations = Some(!settings.turbo_mode);
        cfg.owner_token = Some(brain.token.clone());
        if cancel.load(Ordering::Acquire) {
            return Err("Request cancelled".into());
        }
        update(id, RequestUpdate::Stage("connecting"));
        let ipc_timeout = Duration::from_secs(5);
        let brain_url = format!("ws://127.0.0.1:{}/v1/session", brain.port);
        let t = WsTransport::connect_with(&brain_url, ipc_timeout, ipc_timeout)
            .map_err(|e| format!("Brain IPC connection failed: {e}"))?;
        let backends = win::backends(target.map(|(b, _)| *b), settings.mode == Mode::Background)?;
        if let Some((binding, name)) = target {
            let displays = backends.capture.displays();
            let display = match displays.as_slice() {
                [only] => only.id,
                _ => privacy::private_display(*binding, &displays, &backends.capture.windows()).unwrap_or(1),
            };
            cfg.scope = CaptureScope::Private {
                display,
                binding: *binding,
                name: name.clone(),
            };
        }
        let mut c = Client::new(cfg, t, backends);
        let m = monitor.clone();
        c.set_user_monitor(Box::new(move || m.drain()));
        let ask = ui.clone();
        let current = scope.clone();
        c.set_confirm_asker(Box::new(move |r| {
            let (id, cancelled) = current.borrow().clone();
            let (tx, answer) = mpsc::channel();
            let seconds = app::confirm_wait(r.countdown_s, app::COUNTDOWN_S);
            ask(ToUi::Request {
                id,
                update: RequestUpdate::Event(Box::new(ToUi::Confirm {
                    summary: r.summary.clone(),
                    seconds,
                    reply: tx,
                })),
            });
            wait_for_reply(&answer, &cancelled, Duration::from_secs_f64(seconds + 2.0))
        }));
        let show = ui.clone();
        let current = scope.clone();
        c.set_command_observer(Box::new(move |cmd, at, mapping| {
            let event = match mapping.and_then(|m| app::ink(&cmd.line, &m)) {
                Some(ink) => ToUi::Ink(ink),
                None => ToUi::Point(at, cmd.line.clone()),
            };
            show(ToUi::Request {
                id: current.borrow().0,
                update: RequestUpdate::Event(Box::new(event)),
            });
        }));
        let created = c
            .start(Duration::from_secs(5))
            .map_err(|e| format!("Brain IPC handshake failed: {e}"))?;
        let (recipients, text) = if live {
            (
                vec!["Google Gemini Live microphone audio".into()],
                "ARGUS will stream your microphone to Google Gemini Live for this voice turn. No screen frames are sent, and this mode cannot post desktop input. Stop ends the stream. Continue?".to_string(),
            )
        } else {
            let mut recipients = disclosure::recipients(&created, &disclosure::env_base_url);
            let mut info = disclosure::line(&created, &disclosure::env_base_url);
            let fallback = fallback_model_for(settings, model);
            if !fallback.is_empty()
                && fallback != model
                && let Some(name) = disclosure::recipient(&fallback, &disclosure::env_base_url)
                && !recipients.contains(&name)
            {
                info.push_str(&format!("\nIf the primary fails before responding, {name} may receive the same text and screen as the fallback."));
                recipients.push(name);
            }
            (recipients, app::disclosure(&info))
        };
        let ask = ui.clone();
        let cancelled = cancel.clone();
        let mut gate = consent::Gate::new(
            consent::default_path(),
            false,
            Box::new(move |_| {
                let (reply, answer) = mpsc::channel();
                ask(ToUi::Request {
                    id,
                    update: RequestUpdate::Event(Box::new(ToUi::Consent {
                        text: text.clone(),
                        reply,
                    })),
                });
                Some(
                    if wait_for_reply(&answer, &cancelled, Duration::from_secs(300)) {
                        "yes"
                    } else {
                        "no"
                    }
                    .into(),
                )
            }),
        );
        gate.check(&recipients, &mut |_| {})?;
        monitor.discard_pending();
        c.poll_user()?;
        if c.stopped() {
            return Err("Stopped: Esc pressed twice or input hooks were lost".into());
        }
        Ok(c)
    };

    loop {
        if active
            .as_ref()
            .is_some_and(|(_, cancel)| cancel.load(Ordering::Acquire))
        {
            if let Some(mut c) = client.take() {
                c.release_input();
            }
            active = None;
        }
        let msg = if std::mem::take(&mut warmup) {
            Some(ToWorker::Warmup)
        } else if active.is_some() {
            match rx.try_recv() {
                Ok(msg) => Some(msg),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        } else {
            match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(msg) => Some(msg),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    monitor.discard_pending();
                    // Only restart a child we own, never adopt an unrelated
                    // listener or replay a task which may have changed the UI.
                    if brains.get_mut(&settings.model).is_some_and(Brain::exited) {
                        client = None;
                        brains.remove(&settings.model);
                        let fb = fallback_model_for(&settings, &settings.model);
                        match ensure_brain(&settings.model, &fb, settings.free_tier_only, app::BRAIN_PORT) {
                            Ok(child) => {
                                brains.insert(settings.model.clone(), child);
                                ui(ToUi::Line("The local brain stopped and was restarted.".into()));
                            }
                            Err(error) => ui(ToUi::Line(format!("The local brain stopped. {error}"))),
                        }
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        };
        match msg {
            Some(ToWorker::Quit) => break,
            Some(ToWorker::Warmup) => {
                if let Ok((ready_model, fb)) = resolve_desktop_model(&settings)
                    && brains.get_mut(&ready_model).is_none_or(Brain::exited)
                {
                    brains.remove(&ready_model);
                    match ensure_brain(&ready_model, &fb, settings.free_tier_only, app::BRAIN_PORT) {
                        Ok(started) => {
                            brains.insert(ready_model, started);
                        }
                        Err(error) => ui(ToUi::Line(format!("Could not start the local brain. {error}"))),
                    }
                }
            }
            Some(ToWorker::Target(h)) => front = h,
            Some(ToWorker::Task {
                id,
                text,
                pointer,
                cancel,
            }) => {
                if active.take().is_some()
                    && let Some(mut c) = client.take()
                {
                    c.release_input();
                }
                task_id = None;
                if cancel.load(Ordering::Acquire) {
                    continue;
                }
                let result = (|| {
                    let (model, fallback) = resolve_desktop_model(&settings)?;
                    let target = resolve_target(&settings, front)?;
                    let binding = target.as_ref().map(|(binding, _)| *binding);
                    *scope.borrow_mut() = (id, cancel.clone());
                    let mut c = match client.take() {
                        Some(c) if bound == binding && client_model == model => c,
                        _ => connect(&settings, &model, &mut brains, target.as_ref(), id, &cancel, false)?,
                    };
                    bound = binding;
                    c.set_cancel_flag(cancel.clone());
                    if cancel.load(Ordering::Acquire) {
                        return Ok(None);
                    }
                    monitor.discard_pending();
                    c.capture_once()
                        .map_err(|e| format!("Initial desktop capture failed: {e}"))?;
                    c.send_text_at(&text, pointer)
                        .map_err(|e| format!("Brain IPC submission failed: {e}"))?;
                    Ok::<_, String>(Some((c, model, !fallback.is_empty())))
                })();
                match result {
                    Ok(Some((c, used_model, has_fb))) => {
                        client = Some(c);
                        client_model = used_model.clone();
                        active = Some((id, cancel));
                        last_frame = Instant::now();
                        provider_deadline = (!used_model.starts_with("fake:")).then(|| {
                            super::text_qa::DesktopDeadline::new(last_frame, has_fb)
                        });
                        update(id, RequestUpdate::Stage("request_submitted"));
                    }
                    Ok(None) => {}
                    Err(e) => update(id, RequestUpdate::Failed(e)),
                }
            }
            Some(ToWorker::Live { id, cancel, playback }) => {
                // Live uses a fresh voice-only session, never the previous
                // desktop session containing screen frames or queued commands.
                client = None;
                active = None;
                provider_deadline = None;
                let result = (|| {
                    let model = settings.live_model.as_str();
                    if cancel.load(Ordering::Acquire) || !router::gemini_spec(model, "gemini-live") {
                        return Err("Configure a Gemini Live model before streaming microphone audio".into());
                    }
                    *scope.borrow_mut() = (id, cancel.clone());
                    let mut c = connect(&settings, model, &mut brains, None, id, &cancel, true)?;
                    c.set_cancel_flag(cancel.clone());
                    update(id, RequestUpdate::Stage("live_starting"));
                    let post = ui.clone();
                    let report = Arc::new(move |event| post(ToUi::Voice { id, event }));
                    live_session::run(&mut c, &settings, cancel.clone(), playback, report)
                })();
                if !cancel.load(Ordering::Acquire) {
                    update(
                        id,
                        match result {
                            Ok(()) => RequestUpdate::Done("Gemini Live voice turn".into()),
                            Err(e) => RequestUpdate::Failed(e),
                        },
                    );
                }
            }
            Some(ToWorker::Stop) => {
                if let Some(mut c) = client.take() {
                    c.release_input();
                }
                active = None;
            }
            Some(ToWorker::Mode(mode)) => {
                settings.mode = mode;
                client = None;
                active = None;
            }
            Some(ToWorker::Reconfigure(next)) => {
                if next.model != settings.model
                    || next.fast_model != settings.fast_model
                    || next.live_model != settings.live_model
                {
                    brains.clear();
                }
                settings = next;
                client = None;
                active = None;
                if !brains.contains_key(&settings.model) {
                    warmup = true;
                }
            }
            None => {}
        }

        let (Some(c), Some((id, cancel))) = (client.as_mut(), active.as_ref()) else {
            continue;
        };
        if cancel.load(Ordering::Acquire) {
            continue;
        }
        let id = *id;
        let result = c.poll_user().and_then(|_| c.pump(Duration::from_millis(50)));
        let stage = match &result {
            Ok(Some(BrainEvent::Label(l))) => l.detail.as_deref().unwrap_or(""),
            Ok(Some(BrainEvent::Commands(_) | BrainEvent::Say(_) | BrainEvent::ConfirmRequest(_))) => "provider_first",
            _ => "",
        };
        if let Some(guard) = &mut provider_deadline
            && let Err(error) = guard.observe(stage, Instant::now())
        {
            c.release_input();
            client = None;
            active = None;
            update(id, RequestUpdate::Failed(error.into()));
            continue;
        }
        if stage == "provider_fallback" {
            update(id, RequestUpdate::Stage("provider_fallback"));
        }
        let end = match result {
            _ if c.stopped() => Some(RequestUpdate::Failed(
                "Stopped: Esc pressed twice or input guard tripped".into(),
            )),
            Ok(Some(BrainEvent::Error(e))) => Some(RequestUpdate::Failed(e.message)),
            Ok(Some(BrainEvent::TaskUpdated(t))) if task_id.as_ref() == Some(&t.task_id) && t.state == "done" => {
                Some(RequestUpdate::Done(t.title))
            }
            Ok(Some(BrainEvent::TaskUpdated(t))) if task_id.as_ref() == Some(&t.task_id) && t.state == "stopped" => {
                Some(RequestUpdate::Failed("Desktop request stopped".into()))
            }
            Ok(Some(BrainEvent::TaskUpdated(t))) if matches!(t.state.as_str(), "running" | "active") => {
                task_id = Some(t.task_id);
                None
            }
            Ok(Some(event)) => {
                if matches!(event, BrainEvent::Commands(_) | BrainEvent::Say(_)) {
                    update(id, RequestUpdate::Stage("brain_response"));
                }
                if let Some(event) = app::describe(&event) {
                    update(id, RequestUpdate::Event(Box::new(event)));
                }
                None
            }
            Ok(None) => None,
            Err(e) => Some(RequestUpdate::Failed(format!("Brain IPC failed: {e}"))),
        };
        if let Some(end) = end {
            c.release_input();
            if !matches!(end, RequestUpdate::Done(_)) {
                client = None;
            }
            active = None;
            update(id, end);
        } else if last_frame.elapsed() >= Duration::from_secs(1) {
            last_frame = Instant::now();
            if let Err(e) = c.capture_once() {
                c.release_input();
                client = None;
                active = None;
                update(id, RequestUpdate::Failed(format!("Desktop capture failed: {e}")));
            }
        }
    }
}

fn wait_for_reply(answer: &Receiver<bool>, cancel: &AtomicBool, limit: Duration) -> bool {
    let start = Instant::now();
    while !cancel.load(Ordering::Acquire) && start.elapsed() < limit {
        match answer.recv_timeout(Duration::from_millis(100)) {
            Ok(value) => return value,
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    false
}

fn enqueue_speech(ui: &mut Ui, text: String, test: bool) {
    let id = ui.active_req;
    let post = ui.post.clone();
    let cancel = ui.speech_cancel.clone();
    let report = Arc::new(move |mut event: Value| {
        if !cancel.load(Ordering::Acquire) {
            if test && event["event"] == "playback_finished" {
                event = json!({"event":"completed","result":"Playback finished. Confirm you heard the test phrase."});
            }
            post(ToUi::Voice { id, event });
        }
    });
    let speech = super::speaker::Speech {
        settings: ui.settings.clone(),
        text,
        cancel: ui.speech_cancel.clone(),
        playback: ui.playback.clone(),
        report,
    };
    if ui.voice.try_send(speech).is_ok() {
        ui.speech_pending += 1;
    } else if test {
        fail_request(ui, "Speaker worker is busy or unavailable".into());
    } else {
        push_log(ui, "Speaker worker is busy or unavailable.".into());
    }
}

fn note_front(ui: &mut Ui) {
    if let Some(front) = desktop::Target::front() {
        ui.session.remember(front, false);
    }
    ui.front = ui
        .session
        .last_active_hwnd
        .as_ref()
        .filter(|t| t.live())
        .map(|t| t.hwnd);
}

fn talk_keys_held() -> bool {
    unsafe { GetAsyncKeyState(VK_SPACE.0 as i32) < 0 && GetAsyncKeyState(VK_CONTROL.0 as i32) < 0 }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VoiceTest {
    Command,
    Wake,
    HandsFree,
    Microphone,
    Activity,
    Recognition,
    Pipeline,
    Provider,
    Ai,
}

fn begin_request(ui: &mut Ui, source: &str, command: &str, state: AgentState, label: &str) -> u64 {
    abort_request(ui);
    ui.request_cancel = Arc::new(AtomicBool::new(false));
    ui.speech_cancel = Arc::new(AtomicBool::new(false));
    ui.escape_stops = win::monitor::escape_stops();
    ui.escape_presses = win::monitor::escape_presses();
    ui.active_req = ui.fsm.begin(source, command, state, Some(label));
    let tone = if state == AgentState::Initializing && ui.voice_test == VoiceTest::Wake {
        ArrowTone::Idle
    } else {
        ArrowTone::Thinking
    };
    set_status(ui, label, tone, None);
    ui.active_req
}

fn abort_request(ui: &mut Ui) {
    ui.request_cancel.store(true, Ordering::Release);
    cancel_talk(ui);
    answer_confirm(ui, false);
    ui.speech_cancel.store(true, Ordering::Release);
    ui.speech_pending = 0;
    ui.voice_event["playing"] = json!(false);
    ui.voice_event["microphone_active"] = json!(false);
    set_mic_level(0.0);
    ui.arrow_traj = None;
}

fn fail_request(ui: &mut Ui, error: String) {
    let fatal = is_fatal_session_error(&error);
    if fatal {
        ui.queue.clear();
    }
    abort_request(ui);
    ui.fsm.transition(ui.active_req, AgentState::Failed, Some(&error));
    note_failure(ui, fatal);
    diagnostic_event(
        ui,
        json!({"event":"error", "message":error, "consecutive_failures": ui.consecutive_failures}),
    );
    set_status(ui, &error, ArrowTone::Error, Some(3600));
    push_log(ui, format!("Error: {error}"));
}

fn schedule_listen_cooldown(ui: &mut Ui, cooldown: Duration) {
    let target = Instant::now() + cooldown;
    if target > ui.listen_after {
        ui.listen_after = target;
    }
}

fn classify_error(msg: &str) -> &'static str {
    let m = msg.to_ascii_lowercase();
    if m.contains("timeout") || m.contains("timed out") || m.contains("exceeded") {
        "timeout"
    } else if m.contains("focus") || m.contains("password") || m.contains("denied") || m.contains("permission") {
        "permission_or_focus"
    } else if m.contains("not found") || m.contains("open_not_found") || m.contains("unavailable") {
        "not_found"
    } else if m.contains("no key for") || m.contains("_api_key") || m.contains("api key") {
        "missing_api_key"
    } else if m.contains("429") || m.contains("503") || m.contains("api") || m.contains("connect") || m.contains("http")
    {
        "network_or_api"
    } else if m.contains("uia") || m.contains("accessibility") {
        "uia_unavailable"
    } else {
        "other"
    }
}

fn is_fatal_session_error(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("microphone")
        || m.contains("voice permission")
        || m.contains("brain worker is unavailable")
        || m.contains("screen & app control is off")
        || m.contains("speech runtime unavailable")
        || m.contains("401")
        || m.contains("403")
        || m.contains("unauthorized")
        || m.contains("authentication")
}

fn settle_idle_listen(ui: &mut Ui, label: &str) {
    schedule_listen_cooldown(ui, POST_IDLE_COOLDOWN);
    ui.fsm.transition(ui.active_req, AgentState::Completed, Some(label));
    diagnostic_event(ui, json!({"event":"listen_idle", "result":label}));
    set_status(ui, label, ArrowTone::Idle, Some(900));
}

fn note_failure(ui: &mut Ui, fatal: bool) {
    ui.consecutive_failures = ui.consecutive_failures.saturating_add(1);
    let limit = if fatal {
        MAX_CONSECUTIVE_FAILURES
    } else {
        MAX_CONSECUTIVE_RECOVERABLE_FAILURES
    };
    if ui.consecutive_failures >= limit && ui.session_until.is_some() {
        schedule_listen_cooldown(ui, POST_REPEATED_ERROR_COOLDOWN);
        end_session(ui);
        push_log(
            ui,
            "Session paused after repeated errors — press Ctrl+Shift+Space to resume.".to_string(),
        );
    } else {
        schedule_listen_cooldown(ui, POST_ERROR_COOLDOWN);
    }
}

fn complete_request(ui: &mut Ui, label: &str) {
    ui.consecutive_failures = 0;
    schedule_listen_cooldown(ui, POST_COMPLETE_COOLDOWN);
    ui.fsm.transition(ui.active_req, AgentState::Completed, Some(label));
    diagnostic_event(ui, json!({"event":"completed", "result":label}));
    set_status(ui, label, ArrowTone::Idle, Some(1600));
}

fn arm_session(ui: &mut Ui) {
    ui.auto_paused = false;
    ui.consecutive_failures = 0;
    ui.session_until = Some(Instant::now() + SESSION_IDLE_TIMEOUT);
}

fn end_session(ui: &mut Ui) {
    ui.session_until = None;
}

fn toggle_talk(ui: &mut Ui) {
    arm_session(ui);
    if matches!(ui.voice_test, VoiceTest::Wake | VoiceTest::HandsFree) && ui.talking.is_some() {
        start_voice(ui, VoiceTest::Command, false);
    } else if ui.talking.is_some() {
        finish_talk(ui);
    } else {
        start_voice(ui, VoiceTest::Command, false);
    }
}

fn start_voice(ui: &mut Ui, test: VoiceTest, manual: bool) {
    let uses_microphone = !matches!(test, VoiceTest::Ai | VoiceTest::Provider);
    let background = matches!(test, VoiceTest::Wake | VoiceTest::HandsFree);
    let waiting_for_command = test == VoiceTest::HandsFree && ui.settings.listen_mode == "wake";
    if uses_microphone && !ui.settings.voice_enabled {
        ui.voice_event["last_error"] = json!("Voice permission is off");
        set_status(ui, "Voice permission is off", ArrowTone::Error, Some(2600));
        return;
    }
    if !background {
        note_front(ui);
    }
    let (state, label) = if uses_microphone {
        (AgentState::Initializing, "Starting microphone…")
    } else {
        (
            AgentState::Transcribing,
            if test == VoiceTest::Ai {
                "Testing AI provider…"
            } else {
                "Checking speech engine…"
            },
        )
    };
    ui.voice_test = test;
    let id = begin_request(
        ui,
        if test == VoiceTest::Command || background {
            "voice"
        } else {
            "voice_test"
        },
        "",
        state,
        label,
    );
    ui.voice_event = json!({"request_id": id, "requested_provider": ui.settings.stt});
    if test == VoiceTest::Provider {
        ui.fsm
            .set_deadline(Duration::from_secs(60), "Speech engine readiness check timed out");
    } else if test == VoiceTest::Ai {
        ui.fsm
            .set_deadline(Duration::from_secs(75), "AI provider diagnostic timed out");
    }
    ui.voice_pointer = None;
    let (finish, release) = mpsc::channel();
    let settings = ui.settings.clone();
    let post = ui.post.clone();
    let cancel = ui.request_cancel.clone();
    if uses_microphone {
        ui.talking = Some(Talk {
            started_at: Instant::now(),
            saw_release_before_hold: !talk_keys_held(),
            finish,
        });
        unsafe {
            SetTimer(Some(ui.main), TIMER_TALK, 40, None);
        }
    }
    let streaming = ui.streaming.clone();
    let playback = ui.playback.clone();
    std::thread::spawn(move || {
        let report = {
            let cancel = cancel.clone();
            Arc::new(move |event| {
                if !cancel.load(Ordering::Acquire) {
                    post(ToUi::Voice { id, event });
                }
            })
        };
        let run = || -> Result<(), String> {
            if test == VoiceTest::Ai {
                return voice::speech_worker(&settings, "ai", Vec::new(), &cancel, &*report);
            }
            let native = if test == VoiceTest::Wake {
                Some(super::sherpa::WAKE)
            } else {
                super::sherpa::provider(&settings.stt)
                    .filter(|_| !matches!(test, VoiceTest::Microphone | VoiceTest::Activity))
            };
            if background && native.is_none() {
                return Err("Hands-free listening requires a streaming speech engine".into());
            }
            let mut stream = if let Some(provider) = native {
                report(json!({"event":"recognition_started","provider":provider}));
                match streaming.begin(provider, cancel.clone(), report.clone()) {
                    Ok(stream) => Some(stream),
                    Err(message) => {
                        if background {
                            return Err(message);
                        }
                        report(json!({"event":"recognition_failed","provider":native,"message":message}));
                        None
                    }
                }
            } else {
                None
            };
            let mut fallback = settings.clone();
            if native.is_some() {
                fallback.stt = "windows-speech:auto".into();
            }
            if test == VoiceTest::Provider {
                if let Some(stream) = stream {
                    match stream.finish(&cancel) {
                        Ok(_) => {
                            report(json!({"event":"completed","result":"Speech engine is ready"}));
                            return Ok(());
                        }
                        Err(message) => {
                            report(json!({"event":"recognition_failed","provider":native,"message":message}))
                        }
                    }
                }
                return voice::speech_worker(&fallback, "probe", Vec::new(), &cancel, &*report);
            }
            let started = Instant::now();
            let audio_guard = loop {
                if cancel.load(Ordering::Acquire) {
                    return Ok(());
                }
                if let Ok(guard) = playback.try_lock() {
                    break guard;
                }
                if started.elapsed() > Duration::from_secs(3) {
                    return Err("Speaker has not stopped. Microphone capture was skipped.".into());
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            let capture = voice::record(
                &settings,
                !manual && test != VoiceTest::Microphone,
                background,
                waiting_for_command,
                test == VoiceTest::Wake,
                release,
                &cancel,
                &*report,
                stream.as_mut(),
                None,
            );
            drop(audio_guard);
            let Some((pcm, pointer, heard)) = capture? else {
                return Ok(());
            };
            report(json!({"event":"capture_finished","pointer":pointer}));
            match test {
                VoiceTest::Microphone if pcm.iter().any(|&byte| byte != 0) => {
                    report(json!({"event":"completed","result":"Microphone delivered nonzero PCM"}));
                    return Ok(());
                }
                VoiceTest::Microphone => return Err("Microphone delivered no nonzero samples".into()),
                VoiceTest::Activity => {
                    report(json!({"event":"vad_test_finished"}));
                    return Ok(());
                }
                _ => {}
            }
            if !heard && test != VoiceTest::Wake {
                report(json!({"event":"listen_idle"}));
                return Ok(());
            }
            if let Some(stream) = stream {
                // A streaming hypothesis is never allowed to dispatch an action.
                if heard || test == VoiceTest::Wake {
                    let started = Instant::now();
                    match stream.finish(&cancel) {
                        Ok(text) if test == VoiceTest::Wake => {
                            report(json!({"event":if text.is_empty() { "listen_idle" } else { "wake_accepted" }}));
                            return Ok(());
                        }
                        Ok(text) if !text.is_empty() => {
                            let normalized = text.trim_end_matches(['.', '!', '?']).to_ascii_lowercase();
                            let stop = matches!(
                                normalized.as_str(),
                                "stop" | "cancel" | "stop stop" | "please stop" | "stop please"
                            );
                            report(
                                json!({"event":"transcript","text":text,"stop":stop,"final_stt_ms":started.elapsed().as_millis() as u64}),
                            );
                            return Ok(());
                        }
                        Ok(_) => {
                            report(json!({"event":"listen_idle"}));
                            return Ok(());
                        }
                        result => {
                            if background {
                                if let Err(message) = result {
                                    return Err(message);
                                }
                                report(json!({"event":"listen_idle"}));
                                return Ok(());
                            }
                            let message = result
                                .err()
                                .unwrap_or_else(|| "Streaming recognizer returned no words".into());
                            report(json!({"event":"recognition_failed","provider":native,"message":message}));
                        }
                    }
                }
            }
            if cancel.load(Ordering::Acquire) {
                return Ok(());
            }
            if background {
                report(json!({"event":"listen_idle"}));
                return Ok(());
            }
            voice::speech_worker(&fallback, "transcribe", pcm, &cancel, &*report)
        };
        if let Err(message) = run() {
            report(json!({"event":"error", "message":message}));
        }
    });
    if uses_microphone {
        diagnostic_event(ui, json!({"event":"microphone_initializing"}));
        let standby = test == VoiceTest::Wake;
        set_status(
            ui,
            label,
            if standby { ArrowTone::Idle } else { ArrowTone::Listening },
            None,
        );
        if !standby && !ui.settings.visual.reduced_motion {
            unsafe {
                SetTimer(Some(ui.main), TIMER_WAVE, 60, None);
            }
        }
    } else {
        sync_server(ui);
    }
}

fn finish_talk(ui: &mut Ui) {
    if let Some(talk) = ui.talking.as_ref() {
        let _ = talk.finish.send(voice::pointer());
    }
}

fn talk_poll(ui: &mut Ui) {
    if let Some(talk) = ui.talking.as_mut()
        && !talk.saw_release_before_hold
        && !talk_keys_held()
    {
        let held = talk.started_at.elapsed() >= Duration::from_millis(450);
        talk.saw_release_before_hold = true;
        if held {
            finish_talk(ui);
        }
    }
}

fn cancel_talk(ui: &mut Ui) {
    set_mic_level(0.0);
    if ui.talking.take().is_some() {
        unsafe {
            let _ = KillTimer(Some(ui.main), TIMER_TALK);
            let _ = KillTimer(Some(ui.main), TIMER_WAVE);
        }
    }
}

fn diagnostic_event(ui: &mut Ui, event: Value) {
    let kind = event["event"].as_str().unwrap_or("").to_string();
    let is_voice = ui.voice_event["request_id"].as_u64() == Some(ui.active_req);
    if is_voice {
        if let Some(fields) = event.as_object() {
            for (key, value) in fields {
                if key != "text" && key != "event" && key != "pointer" && key != "message" {
                    ui.voice_event[key] = value.clone();
                }
            }
        }
        match kind.as_str() {
            "recording_started" => ui.voice_event["microphone_active"] = json!(true),
            "recording_ended" | "error" | "cancelled" | "listen_idle" => {
                ui.voice_event["microphone_active"] = json!(false)
            }
            "speech_onset" => ui.voice_event["speech"] = json!(true),
            "wake_ready" => ui.voice_event["wake_ready"] = json!(true),
            "recognition_started" => ui.voice_event["provider_ready"] = json!(false),
            "recognition_ready" => ui.voice_event["provider_ready"] = json!(true),
            "partial_transcript" => ui.voice_event["partial"] = event["text"].clone(),
            "transcript" => ui.voice_event["transcript"] = event["text"].clone(),
            _ => {}
        }
        if kind == "audio_level" {
            set_mic_level(if ui.voice_test == VoiceTest::Wake {
                0.0
            } else {
                event["rms"].as_f64().unwrap_or(0.0) as f32
            });
            // The watchdog refreshes the panel even with reduced motion enabled.
            return;
        }
        if kind == "partial_transcript" {
            return;
        }
        ui.voice_event["last_event"] = json!(kind);
        if matches!(
            kind.as_str(),
            "error" | "recognition_failed" | "failed" | "tts_fallback" | "tts_error"
        ) {
            ui.voice_event["last_error"] = event["message"].clone();
        }
        let time_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        append_log(&voice_log_record(&event, ui.active_req, ui.fsm.state(), time_ms));
    }
}

fn voice_update(ui: &mut Ui, event: Value) {
    let kind = event["event"].as_str().unwrap_or("");
    diagnostic_event(ui, event.clone());
    match kind {
        "recording_started" => {
            let (label, tone) = match ui.voice_test {
                VoiceTest::Wake => ("Listening for Argus wake up…", ArrowTone::Idle),
                VoiceTest::HandsFree if ui.session_until.is_some() => {
                    ("Listening for next command…", ArrowTone::Listening)
                }
                VoiceTest::HandsFree if ui.settings.listen_mode == "wake" => {
                    ("Ready for your command", ArrowTone::Listening)
                }
                _ => ("Listening…", ArrowTone::Listening),
            };
            ui.fsm.transition(ui.active_req, AgentState::Listening, Some(label));
            set_status(ui, label, tone, None);
        }
        "capture_finished" => {
            cancel_talk(ui);
            ui.voice_pointer = serde_json::from_value(event["pointer"].clone()).unwrap_or(None);
            if ui.voice_test != VoiceTest::Wake {
                ui.fsm.transition(ui.active_req, AgentState::Transcribing, None);
                set_status(ui, "Transcribing…", ArrowTone::Thinking, None);
            }
        }
        "recognition_ready"
            if ui.voice_test == VoiceTest::Provider
                && !event["provider"].as_str().is_some_and(|p| p.starts_with("sherpa:")) =>
        {
            complete_request(ui, "Speech engine is ready");
        }
        "recognition_failed" => {
            push_log(
                ui,
                format!(
                    "Speech fallback: {}",
                    event["message"].as_str().unwrap_or("Engine failed")
                ),
            );
        }
        "wake_detected" if ui.voice_test == VoiceTest::Wake => finish_talk(ui),
        "wake_accepted" if ui.voice_test == VoiceTest::Wake => {
            complete_request(ui, "Argus wake word detected");
            arm_session(ui);
            start_voice(ui, VoiceTest::HandsFree, false);
        }
        "listen_idle" => {
            cancel_talk(ui);
            settle_idle_listen(ui, "Listening cycle ended");
        }
        "playback_started" => {
            ui.voice_event["playing"] = json!(true);
            if !ui.fsm.state().is_active() {
                set_status(ui, "Speaking…", ArrowTone::Idle, None);
            }
        }
        "playback_finished" => {
            ui.voice_event["playing"] = json!(false);
            ui.speech_pending = ui.speech_pending.saturating_sub(1);
            if !ui.fsm.state().is_active() {
                set_status(ui, "Ready", ArrowTone::Idle, Some(1000));
            }
        }
        "transcript" => {
            if ui.voice_test == VoiceTest::HandsFree {
                note_front(ui);
            }
            let text = event["text"].as_str().unwrap_or("");
            if crate::voice_capture::empty_transcript(text) {
                settle_idle_listen(ui, "Ready");
                return;
            }
            if ui.session_until.is_some() {
                ui.session_until = Some(Instant::now() + SESSION_IDLE_TIMEOUT);
            }
            ui.fsm.set_command(ui.active_req, text);
            push_log(ui, format!("Heard: {text}"));
            if ui.voice_test == VoiceTest::Recognition {
                complete_request(ui, "Speech recognized");
            } else if event["stop"].as_bool().unwrap_or(false) {
                stop_request(ui);
            } else if ui.settings.control_enabled {
                route_request(ui, text.to_string(), ui.voice_pointer, true);
            } else {
                fail_request(ui, "Screen & App Control is off. Enable it in Permissions.".into());
            }
        }
        "vad_test_finished" if ui.voice_event["speech"].as_bool().unwrap_or(false) => {
            complete_request(ui, "Voice activity detected");
        }
        "vad_test_finished" => fail_request(ui, "Voice activity did not reach the configured threshold".into()),
        "tts_error" if ui.fsm.state() == AgentState::Speaking => {
            fail_request(ui, event["message"].as_str().unwrap_or("Speech playback failed").into());
        }
        "tts_error" => {
            ui.voice_event["playing"] = json!(false);
            ui.speech_pending = ui.speech_pending.saturating_sub(1);
        }
        "completed" => {
            if ui.fsm.state() == AgentState::Speaking {
                ui.voice_event["playing"] = json!(false);
                ui.speech_pending = ui.speech_pending.saturating_sub(1);
            }
            complete_request(ui, event["result"].as_str().unwrap_or("Test complete"));
        }
        "error" => {
            if matches!(ui.voice_test, VoiceTest::Wake | VoiceTest::HandsFree) {
                ui.listen_after = Instant::now() + Duration::from_secs(2);
            }
            fail_request(ui, event["message"].as_str().unwrap_or("Voice request failed").into());
        }
        _ => {}
    }
    sync_server(ui);
}

// ------------------------------------------------ sleek floating Arrow HUD

fn premul(r: u8, g: u8, b: u8, a: f32) -> u32 {
    let a = a.clamp(0.0, 1.0);
    let ai = (a * 255.0).round() as u32;
    let ri = (r as f32 * a).round() as u32;
    let gi = (g as f32 * a).round() as u32;
    let bi = (b as f32 * a).round() as u32;
    (ai << 24) | (ri << 16) | (gi << 8) | bi
}

fn blend_over(dst: u32, r: u8, g: u8, b: u8, a: f32) -> u32 {
    let a = a.clamp(0.0, 1.0);
    let da = ((dst >> 24) & 0xFF) as f32 / 255.0;
    let dr = ((dst >> 16) & 0xFF) as f32 / 255.0;
    let dg = ((dst >> 8) & 0xFF) as f32 / 255.0;
    let db = (dst & 0xFF) as f32 / 255.0;
    let oa = a + da * (1.0 - a);
    if oa <= 0.0001 {
        return 0;
    }
    let or = (r as f32 / 255.0 * a + dr * (1.0 - a)).clamp(0.0, 1.0);
    let og = (g as f32 / 255.0 * a + dg * (1.0 - a)).clamp(0.0, 1.0);
    let ob = (b as f32 / 255.0 * a + db * (1.0 - a)).clamp(0.0, 1.0);
    (((oa * 255.0).round() as u32) << 24)
        | (((or * 255.0).round() as u32) << 16)
        | (((og * 255.0).round() as u32) << 8)
        | ((ob * 255.0).round() as u32)
}

fn sd_rounded_rect(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let dx = (px - cx).abs() - (hw - r);
    let dy = (py - cy).abs() - (hh - r);
    let ox = dx.max(0.0);
    let oy = dy.max(0.0);
    (ox * ox + oy * oy).sqrt() + dx.max(dy).min(0.0) - r
}

/// Record a completed or interrupted motion metric into memory + telemetry.jsonl.
fn record_motion(ui: &mut Ui, m: MotionMetrics) {
    ui.motion_metrics.push_back(m);
    while ui.motion_metrics.len() > 30 {
        ui.motion_metrics.pop_front();
    }
    append_log(&json!({"motion": {
        "req_id": m.req_id,
        "planned_ms": m.planned_ms,
        "actual_ms": m.actual_ms,
        "first_frame_ms": m.first_frame_ms,
        "interrupted": m.interrupted,
        "error_px": m.error_px,
    }}));
}

/// Show an animated rounded glowing highlight rectangle around a REAL grounded window.
fn show_target_highlight(ui: &Ui, bounds: [i32; 4], hide_after_ms: u32) {
    if !ui.settings.visual.target_highlight {
        return;
    }
    let pad = 6;
    let x = bounds[0] - pad;
    let y = bounds[1] - pad;
    let w = (bounds[2] - bounds[0] + pad * 2).clamp(48, 3840);
    let h = (bounds[3] - bounds[1] + pad * 2).clamp(48, 2160);
    let (ar, ag, ab) = ui.settings.visual.accent_rgb();
    let intensity = ui.settings.visual.anim_intensity.clamp(0.2, 1.0);

    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let mut bits = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(screen_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            return;
        };
        let old_bmp = SelectObject(mem_dc, bmp.into());
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
        let cx = w as f32 * 0.5;
        let cy = h as f32 * 0.5;
        let hw = cx - 4.0;
        let hh = cy - 4.0;
        let radius = 14.0f32.min(hw).min(hh);

        // Only shade the border band (fast O(perimeter) skip for large 2880px windows!).
        for py_i in 0..h {
            let py = py_i as f32 + 0.5;
            let near_y = py_i < 24 || py_i >= h - 24;
            for px_i in 0..w {
                if !near_y && px_i >= 24 && px_i < w - 24 {
                    pixels[(py_i * w + px_i) as usize] = 0;
                    continue;
                }
                let px = px_i as f32 + 0.5;
                let d = sd_rounded_rect(px, py, cx, cy, hw, hh, radius).abs();
                let col = if d < 6.5 {
                    let a = ((1.0 - d / 6.5).powi(2)) * 0.85 * intensity;
                    premul(ar, ag, ab, a)
                } else {
                    0
                };
                pixels[(py_i * w + px_i) as usize] = col;
            }
        }

        let dst_pos = POINT { x, y };
        let src_pos = POINT { x: 0, y: 0 };
        let size = SIZE { cx: w, cy: h };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            ui.highlight,
            Some(screen_dc),
            Some(&dst_pos),
            Some(&size),
            Some(mem_dc),
            Some(&src_pos),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        let _ = ShowWindow(ui.highlight, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            ui.highlight,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let _ = KillTimer(Some(ui.main), TIMER_HIGHLIGHT_HIDE);
        SetTimer(Some(ui.main), TIMER_HIGHLIGHT_HIDE, hide_after_ms, None);
        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
}

/// Render the exact user-supplied sleek rounded cursor silhouette with live
/// visual customization (scale, accent, theme, opacity), audio-reactive waveform
/// bars while listening, and glowing tip halo.
fn render_arrow_at(ui: &Ui, pos: (f64, f64)) {
    let text = ui.arrow_text.chars().take(34).collect::<String>();
    let wave_extra = if ui.arrow_tone == ArrowTone::Listening { 48 } else { 0 };
    let w = (164 + wave_extra + (text.len().min(34) as i32) * 12).clamp(268, 610);
    let h = 128;
    let accent = ui.settings.visual.accent_rgb();
    let (ar, ag, ab) = match ui.arrow_tone {
        ArrowTone::Idle => accent,
        ArrowTone::Listening => (0x22, 0xC5, 0x5E), // Emerald green
        ArrowTone::Thinking => accent,
        ArrowTone::Error => (0xEF, 0x44, 0x44), // Coral red
    };
    let is_light = ui.settings.visual.theme == "light";
    let (pill_r_c, pill_g_c, pill_b_c, text_clr) = if is_light {
        (248u8, 250u8, 252u8, COLORREF(0x002A_170F))
    } else {
        (14u8, 16u8, 23u8, COLORREF(0x00F6_F4F3))
    };
    let opacity = ui.settings.visual.opacity.clamp(0.55, 1.0);
    let intensity = if ui.settings.visual.reduced_motion {
        0.25
    } else {
        ui.settings.visual.anim_intensity.clamp(0.1, 1.0)
    };
    let scale = ui.settings.visual.cursor_scale.clamp(0.6, 1.4);
    let lvl = (mic_level() * 14.0).clamp(0.0, 1.0);

    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let mut bits = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(screen_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            return;
        };
        let old_bmp = SelectObject(mem_dc, bmp.into());
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);

        let pill_l = 100.0f32;
        let pill_r = w as f32 - 12.0;
        let pill_cx = (pill_l + pill_r) * 0.5;
        let pill_hw = (pill_r - pill_l) * 0.5;
        let pill_cy = 58.0f32;
        let pill_hh = 25.0f32;

        let cursor_ox: i32 = 4;
        let cursor_oy: i32 = 8;
        let tip_x = (cursor_ox + CURSOR_TIP_X) as f32;
        let tip_y = (cursor_oy + CURSOR_TIP_Y) as f32;
        let pulse = 1.0
            + if ui.arrow_tone == ArrowTone::Listening {
                lvl * 0.35 + (ui.wave_phase.sin() * 0.12)
            } else {
                0.0
            };

        for y in 0..h {
            for x in 0..w {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let mut col = 0u32;

                let pd = sd_rounded_rect(px, py, pill_cx, pill_cy, pill_hw, pill_hh, 25.0);
                if pd < 9.0 && pd >= 0.0 {
                    let sh = ((1.0 - pd / 9.0).powi(2)) * 0.32 * opacity;
                    col = premul(0, 0, 0, sh);
                }
                if pd < 1.2 {
                    let cover = (0.7 - pd).clamp(0.0, 1.0);
                    col = blend_over(col, pill_r_c, pill_g_c, pill_b_c, cover * opacity);
                }
                if pd.abs() < 1.6 {
                    let border_a = (1.3 - pd.abs()).clamp(0.0, 1.0);
                    col = blend_over(col, ar, ag, ab, border_a * 0.7 * intensity);
                }

                // Audio-reactive glowing ring at the cursor tip
                let ring_r = 13.0 * pulse;
                let tip_dist = ((px - tip_x).powi(2) + (py - tip_y).powi(2)).sqrt();
                if tip_dist < ring_r + 10.0 && tip_dist > 4.0 {
                    let ring = (1.0 - ((tip_dist - ring_r).abs() / 6.5)).clamp(0.0, 1.0);
                    col = blend_over(col, ar, ag, ab, ring * (0.48 * intensity + lvl * 0.25));
                }

                // Scaled sampling of the user-supplied cursor mask
                let mx = ((x - cursor_ox - CURSOR_TIP_X) as f32 / scale + CURSOR_TIP_X as f32).round() as i32;
                let my = ((y - cursor_oy - CURSOR_TIP_Y) as f32 / scale + CURSOR_TIP_Y as f32).round() as i32;
                let smx = ((x - cursor_ox - 2 - CURSOR_TIP_X) as f32 / scale + CURSOR_TIP_X as f32).round() as i32;
                let smy = ((y - cursor_oy - 4 - CURSOR_TIP_Y) as f32 / scale + CURSOR_TIP_Y as f32).round() as i32;
                if smx >= 0 && smy >= 0 && (smx as usize) < CURSOR_W && (smy as usize) < CURSOR_H {
                    let sa = CURSOR_OUTLINE[smy as usize * CURSOR_W + smx as usize] as f32 / 255.0;
                    if sa > 0.01 {
                        col = blend_over(col, 0, 0, 0, sa * 0.34);
                    }
                }
                if mx >= 0 && my >= 0 && (mx as usize) < CURSOR_W && (my as usize) < CURSOR_H {
                    let idx = my as usize * CURSOR_W + mx as usize;
                    let oa = CURSOR_OUTLINE[idx] as f32 / 255.0;
                    let fa = CURSOR_ALPHA[idx] as f32 / 255.0;
                    if oa > 0.01 {
                        col = blend_over(col, 255, 255, 255, oa);
                    }
                    if fa > 0.01 {
                        col = blend_over(col, 10, 11, 15, fa);
                    }
                }

                // Real-time audio waveform bars on the right side of the pill when listening
                if ui.arrow_tone == ArrowTone::Listening && (y >= 42 && y <= 74) {
                    let base_x = w - 54;
                    for bar in 0..5 {
                        let bx = base_x + bar * 8;
                        if x >= bx && x < bx + 4 {
                            let wave =
                                (0.35 + 0.65 * (ui.wave_phase + bar as f32 * 0.9).sin().abs()) * (0.28 + lvl * 0.72);
                            let half_h = (wave * 13.0).max(2.5);
                            if (py - pill_cy).abs() <= half_h {
                                col = blend_over(col, ar, ag, ab, 0.95);
                            }
                        }
                    }
                }

                pixels[(y * w + x) as usize] = col;
            }
        }

        let font = CreateFontW(
            -21,
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            w!("Segoe UI"),
        );
        let old_font = SelectObject(mem_dc, font.into());
        SetBkMode(mem_dc, TRANSPARENT);
        SetTextColor(mem_dc, text_clr);
        let u16_text: Vec<u16> = text.encode_utf16().collect();
        let _ = TextOutW(mem_dc, 118, 44, &u16_text);
        SelectObject(mem_dc, old_font);
        let _ = DeleteObject(font.into());

        for y in 36..82 {
            for x in 112..(w - 14 - wave_extra) {
                let p = &mut pixels[(y * w + x) as usize];
                let r = (*p >> 16) & 0xFF;
                let g = (*p >> 8) & 0xFF;
                let b = *p & 0xFF;
                let a = (*p >> 24) & 0xFF;
                if a == 0 && (r | g | b) != 0 {
                    *p = (0xFFu32 << 24) | (r << 16) | (g << 8) | b;
                }
            }
        }

        let mut area = RECT::default();
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut area as *mut _ as *mut _),
            Default::default(),
        );
        let dst_x = (pos.0 as i32 - (cursor_ox + CURSOR_TIP_X)).clamp(area.left, (area.right - w).max(area.left));
        let dst_y = (pos.1 as i32 - (cursor_oy + CURSOR_TIP_Y)).clamp(area.top, (area.bottom - h).max(area.top));
        let dst_pos = POINT { x: dst_x, y: dst_y };
        let src_pos = POINT { x: 0, y: 0 };
        let size = SIZE { cx: w, cy: h };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            ui.arrow,
            Some(screen_dc),
            Some(&dst_pos),
            Some(&size),
            Some(mem_dc),
            Some(&src_pos),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
}

/// Smoothly glide the cursor along a Cubic Bézier trajectory with ease-in-out
/// and velocity continuity on retargeting (zero hardcoded downward bias!).
fn glide_arrow_to(ui: &mut Ui, tx: f64, ty: f64, label: &str, tone: ArrowTone, hide_after_ms: u32) {
    let now = Instant::now();
    // If retargeting mid-flight, log the interrupted animation metric accurately.
    if let Some(prev) = ui.arrow_traj.take() {
        let m = prev.metrics(now, ui.arrow_pos, true);
        record_motion(ui, m);
    }
    ui.arrow_text = label.to_string();
    ui.arrow_tone = tone;
    ui.status = label.to_string();
    sync_server(ui);
    let from = ui.arrow_pos;
    let init_vel = Some(ui.arrow_vel).filter(|v| v.x.abs() > 1.0 || v.y.abs() > 1.0);
    ui.curve_variant = ui.curve_variant.wrapping_add(1);
    let req_id = ui.active_req;
    let speed = ui.settings.visual.cursor_speed as f64;
    let reduced = ui.settings.visual.reduced_motion;
    let mut traj = BezierTrajectory::plan_with_options(
        from,
        Point2::new(tx, ty),
        init_vel,
        now,
        Some(hide_after_ms),
        ui.curve_variant,
        req_id,
        speed,
        reduced,
    );
    let (p0, _, _) = traj.sample_mut(now);
    ui.arrow_traj = Some(traj);
    render_arrow_at(ui, (p0.x, p0.y));
    unsafe {
        let _ = KillTimer(Some(ui.main), TIMER_ARROW_HIDE);
        let _ = ShowWindow(ui.arrow, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            ui.arrow,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        SetTimer(Some(ui.main), TIMER_ARROW_ANIM, 16, None);
    }
}

fn arrow_anim_tick(ui: &mut Ui) {
    let now = Instant::now();
    let Some(mut traj) = ui.arrow_traj else {
        unsafe {
            let _ = KillTimer(Some(ui.main), TIMER_ARROW_ANIM);
        }
        return;
    };
    let (pos, vel, done) = traj.sample_mut(now);
    ui.arrow_pos = pos;
    ui.arrow_vel = vel;
    ui.arrow_traj = Some(traj);
    render_arrow_at(ui, (pos.x, pos.y));
    if done {
        let hide_ms = traj.hide_after_ms().unwrap_or(1400);
        let m = traj.metrics(now, pos, false);
        ui.arrow_traj = None;
        ui.arrow_vel = Point2::new(0.0, 0.0);
        record_motion(ui, m);
        sync_server(ui);
        unsafe {
            let _ = KillTimer(Some(ui.main), TIMER_ARROW_ANIM);
            SetTimer(Some(ui.main), TIMER_ARROW_HIDE, hide_ms, None);
        }
    }
}

fn hide_arrow(ui: &Ui) {
    unsafe {
        let _ = KillTimer(Some(ui.main), TIMER_ARROW_HIDE);
        let _ = ShowWindow(ui.arrow, SW_HIDE);
    }
}

// ------------------------------------------------------------ action handling

fn apply_settings(ui: &mut Ui, mut s: Settings, key: String) {
    if s.drive_allowed && !ui.settings.drive_allowed {
        if ui.fsm.state().is_active() || ui.speech_pending > 0 {
            stop_request(ui);
        }
        let ok = message_box(
            ui.main,
            "Drive mode uses your real mouse and keyboard. Touching them takes over, and Esc twice stops everything. Allow it?",
            MB_YESNO | MB_ICONWARNING,
        ) == IDYES;
        if !ok {
            s.drive_allowed = false;
            if s.mode == Mode::Drive {
                s.mode = Mode::Background;
            }
        }
    }
    if !key.is_empty() {
        let trimmed = key.trim();
        let target_env = if trimmed.starts_with("gsk_") {
            Some("GROQ_API_KEY")
        } else if trimmed.starts_with("nvapi-") {
            Some("NVIDIA_API_KEY")
        } else if trimmed.starts_with("sk-or-") {
            Some("OPENROUTER_API_KEY")
        } else if trimmed.starts_with("AIza") {
            Some("GEMINI_API_KEY")
        } else {
            app::key_env(&s.model)
                .or_else(|| app::key_env(&s.fast_model))
                .or_else(|| app::key_env(&s.fallback_model))
                .or_else(|| app::key_env(&s.live_model))
        };
        if let Some(env) = target_env {
            match write_key(env, trimmed) {
                Ok(()) => push_log(ui, format!("Key saved as {env} in Credential Manager.")),
                Err(e) => push_log(ui, e),
            }
        } else {
            push_log(ui, "This brain needs no API key; key was not saved.".into());
        }
    }
    if ui.settings.speak && !s.speak {
        ui.speech_cancel.store(true, Ordering::Release);
        ui.speech_pending = 0;
        ui.voice_event["playing"] = json!(false);
    }
    let listening_changed = s.listen_mode != ui.settings.listen_mode
        || s.input_device != ui.settings.input_device
        || s.voice_enabled != ui.settings.voice_enabled
        || s.stt != ui.settings.stt
        || s.reduce_rumble != ui.settings.reduce_rumble
        || s.vad_sensitivity != ui.settings.vad_sensitivity
        || s.endpoint_ms != ui.settings.endpoint_ms;
    if listening_changed
        || !s.voice_enabled
        || !s.control_enabled
        || s.model != ui.settings.model
        || s.fast_model != ui.settings.fast_model
        || s.live_model != ui.settings.live_model
        || s.stt != ui.settings.stt
        || s.mode != ui.settings.mode
        || s.private != ui.settings.private
    {
        ui.queue.clear();
        if ui.fsm.state().is_active() {
            stop_request(ui);
        }
        if s.private != ui.settings.private || s.mode != ui.settings.mode {
            ui.session = desktop::Session::default();
            ui.front = None;
        }
    }
    let changed_worker_settings = s.model != ui.settings.model
        || s.fast_model != ui.settings.fast_model
        || s.live_model != ui.settings.live_model
        || s.stt != ui.settings.stt
        || s.mode != ui.settings.mode
        || s.private != ui.settings.private
        || s.drive_allowed != ui.settings.drive_allowed;
    if listening_changed {
        ui.auto_paused = false;
        ui.listen_after = Instant::now();
    }
    if let Err(error) = save_settings(&s) {
        push_log(ui, error.clone());
        set_status(ui, &error, ArrowTone::Error, Some(3000));
        return;
    }
    ui.settings = s.clone();
    if changed_worker_settings {
        let _ = ui.worker.send(ToWorker::Reconfigure(s));
    }
    push_log(ui, "Settings saved.".into());
    sync_server(ui);
}

fn post_fast(hwnd_raw: isize, tx: &Sender<FastEvent>, ev: FastEvent) {
    if tx.send(ev).is_ok() {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_FAST_EVENT, WPARAM(0), LPARAM(0));
        }
    }
}

/// Execute a deterministic Jarvis action with real UIA/Win32 grounding and
/// closed-loop post-action verification off the UI thread.
fn run_fast_action(ui: &mut Ui, mut action: jarvis::FastAction) {
    if action.kind == ActionKind::ScrollMore {
        if let Some((_, hwnd, is_down)) = ui
            .session
            .last_scroll
            .filter(|(t, _, _)| t.elapsed() <= Duration::from_secs(15))
        {
            action.kind = if is_down {
                ActionKind::ScrollDown
            } else {
                ActionKind::ScrollUp
            };
            action.label = if is_down {
                "Scrolling down more…".into()
            } else {
                "Scrolling up more…".into()
            };
            if let Some(t) = desktop::Target::at(hwnd) {
                ui.session.remember(t, false);
            }
        } else {
            fail_request(ui, "Scroll up or down first before asking for more".into());
            return;
        }
    }
    let req_id = ui.active_req;
    let hwnd_raw = ui.main.0 as isize;
    let tx = ui.fast_tx.clone();
    let cancel = ui.request_cancel.clone();
    let mode = ui.settings.mode;
    let target = match action.kind {
        ActionKind::CloseActive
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
        | ActionKind::EditShortcut(_)
        | ActionKind::Write
        | ActionKind::CalculatorInput
        | ActionKind::UiControl(_)
        | ActionKind::MinimizeActive
        | ActionKind::MaximizeActive
        | ActionKind::RestoreActive
        | ActionKind::Media(_)
        | ActionKind::SwitchWindow => ui.session.select(&action),
        _ => None,
    };
    // Bind before asking. A change of foreground during the prompt must
    // never redirect an approved action to a different app.
    // Routine window/tab closes and ordinary prose in Notepad run without
    // modal ARGUS prompts (native Save changes dialogs are still respected).
    // Turbo mode skips non-secret local confirmations; actual secret literals
    // still ask even in Notepad.
    let needs_confirm = if let Some(t) = &target {
        match action.kind {
            ActionKind::Write => jarvis::literal_needs_approval_for_target(&t.exe, &action.target),
            ActionKind::UiControl(jarvis::UiControlOp::TypeInField { ref text, .. }) => {
                jarvis::literal_needs_approval_for_target(&t.exe, text)
            }
            ActionKind::CloseActive | ActionKind::CloseTab => false,
            _ => false,
        }
    } else {
        false
    };
    let approval = if let Some(t) = &target
        && needs_confirm
    {
        let (reply, answer) = mpsc::channel();
        let summary = if matches!(action.kind, ActionKind::Write | ActionKind::UiControl(_)) {
            format!("Type text that looks like a secret/credential into {}?", t.exe)
        } else {
            format!("Confirm action on {}?", t.exe)
        };
        ui.fsm
            .set_deadline(Duration::from_secs(18), "Action confirmation expired");
        show_confirm(ui, summary, 15.0, reply);
        Some(answer)
    } else {
        None
    };
    std::thread::spawn(move || {
        let _ = win::init();
        let exes: Vec<&str> = action.verify_exes.clone();
        let titles: Vec<&str> = action.verify_titles.clone();

        match action.kind {
            ActionKind::MinimizeActive
            | ActionKind::MaximizeActive
            | ActionKind::RestoreActive
            | ActionKind::CloseActive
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
            | ActionKind::EditShortcut(_)
            | ActionKind::Write
            | ActionKind::CalculatorInput
            | ActionKind::UiControl(_)
            | ActionKind::SwitchWindow => {
                let result = (|| {
                    let t = target.ok_or("No unambiguous app window is available. Select the intended app first.")?;
                    if let Some(answer) = approval
                        && !wait_for_reply(&answer, &cancel, Duration::from_secs(16))
                    {
                        return Ok(if action.kind == ActionKind::Write {
                            "Typing cancelled"
                        } else {
                            "Close cancelled"
                        }
                        .into());
                    }
                    post_fast(
                        hwnd_raw,
                        &tx,
                        FastEvent::State {
                            req_id,
                            state: AgentState::Executing,
                            label: action.label.clone(),
                            tone: ArrowTone::Thinking,
                        },
                    );
                    let label = desktop::perform(&t, &action, mode, &cancel)?;
                    post_fast(
                        hwnd_raw,
                        &tx,
                        FastEvent::Target {
                            req_id,
                            target: t,
                            kind: action.kind,
                        },
                    );
                    Ok::<String, String>(label)
                })();
                let (state, tone, label) = match result {
                    Ok(label) => (AgentState::Completed, ArrowTone::Idle, label),
                    Err(error) => (AgentState::Failed, ArrowTone::Error, error),
                };
                post_fast(
                    hwnd_raw,
                    &tx,
                    FastEvent::Finish {
                        req_id,
                        state,
                        tone,
                        log: label.clone(),
                        label,
                        hide_after_ms: 1800,
                    },
                );
            }
            ActionKind::AdjustVolume(_)
            | ActionKind::SetVolume(_)
            | ActionKind::Mute(_)
            | ActionKind::Media(_)
            | ActionKind::Screenshot => {
                post_fast(
                    hwnd_raw,
                    &tx,
                    FastEvent::State {
                        req_id,
                        state: AgentState::Executing,
                        label: action.label,
                        tone: ArrowTone::Thinking,
                    },
                );
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                let result = match action.kind {
                    ActionKind::Screenshot => win::ground::screenshot(|| cancel.load(Ordering::Acquire)),
                    ActionKind::Media(cmd) => {
                        if let Some(ref bt) = target
                            && win::browser::is_browser_exe(&bt.exe)
                        {
                            win::browser::browser_play_pause(bt, cmd, &cancel)
                        } else {
                            win::ground::perform_audio_action(&action.kind)
                        }
                    }
                    _ => win::ground::perform_audio_action(&action.kind),
                };
                let (state, tone, label) = match result {
                    Ok(label) => (AgentState::Completed, ArrowTone::Idle, label),
                    Err(label) => (AgentState::Failed, ArrowTone::Error, label),
                };
                post_fast(
                    hwnd_raw,
                    &tx,
                    FastEvent::Finish {
                        req_id,
                        state,
                        tone,
                        log: label.clone(),
                        label,
                        hide_after_ms: 1600,
                    },
                );
            }
            ActionKind::SelectChromeProfile => {
                post_fast(
                    hwnd_raw,
                    &tx,
                    FastEvent::State {
                        req_id,
                        state: AgentState::Executing,
                        label: action.label.clone(),
                        tone: ArrowTone::Thinking,
                    },
                );
                match win::browser::select_chrome_profile(&action.target, &cancel) {
                    Ok((target, label)) => {
                        post_fast(
                            hwnd_raw,
                            &tx,
                            FastEvent::Target {
                                req_id,
                                target,
                                kind: ActionKind::SelectChromeProfile,
                            },
                        );
                        post_fast(
                            hwnd_raw,
                            &tx,
                            FastEvent::Finish {
                                req_id,
                                state: AgentState::Completed,
                                tone: ArrowTone::Idle,
                                hide_after_ms: 1700,
                                log: label.clone(),
                                label,
                            },
                        );
                    }
                    Err(error) => {
                        post_fast(
                            hwnd_raw,
                            &tx,
                            FastEvent::Finish {
                                req_id,
                                state: AgentState::Failed,
                                tone: ArrowTone::Error,
                                hide_after_ms: 3000,
                                log: error.clone(),
                                label: error,
                            },
                        );
                    }
                }
            }
            ActionKind::ScrollMore => {}
            ActionKind::Launch | ActionKind::OpenUrl | ActionKind::SearchFiles { .. } => {
                // Snapshot matching windows before launching.
                let before: Vec<isize> = win::ground::matching_windows(&exes, &titles)
                    .into_iter()
                    .map(|w| w.hwnd)
                    .collect();

                // Phase 2: Execute via Windows Shell (and cancel any prior thinking state).
                post_fast(
                    hwnd_raw,
                    &tx,
                    FastEvent::State {
                        req_id,
                        state: AgentState::Executing,
                        label: action.label.clone(),
                        tone: ArrowTone::Thinking,
                    },
                );
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                if let Err(e) = jarvis::launch(&action, || cancel.load(Ordering::Acquire)) {
                    post_fast(
                        hwnd_raw,
                        &tx,
                        FastEvent::Finish {
                            req_id,
                            state: AgentState::Failed,
                            label: e.clone(),
                            tone: ArrowTone::Error,
                            hide_after_ms: 3000,
                            log: format!("Error: {e}"),
                        },
                    );
                    return;
                }

                if exes.is_empty() && titles.is_empty() {
                    post_fast(
                        hwnd_raw,
                        &tx,
                        FastEvent::Finish {
                            req_id,
                            state: AgentState::Completed,
                            label: format!("Open request sent for {}", action.subject),
                            tone: ArrowTone::Idle,
                            hide_after_ms: 1700,
                            log: format!("Open request sent for {}", action.subject),
                        },
                    );
                    return;
                }

                // Phase 3: Closed-loop verification against the real desktop.
                post_fast(
                    hwnd_raw,
                    &tx,
                    FastEvent::State {
                        req_id,
                        state: AgentState::Verifying,
                        label: format!("Verifying {}…", action.subject),
                        tone: ArrowTone::Thinking,
                    },
                );
                if let Some(win_found) =
                    win::ground::verify_window(&before, &exes, &titles, Duration::from_secs(5), || {
                        cancel.load(Ordering::Acquire)
                    })
                {
                    let launched = desktop::Target::at(win_found.hwnd);
                    if matches!(action.kind, ActionKind::SearchFiles { .. }) {
                        let result = launched
                            .as_ref()
                            .filter(|t| !before.contains(&t.hwnd))
                            .ok_or_else(|| "Explorer did not create a new search window".to_string())
                            .and_then(|t| desktop::search_files(t, &action.target, &cancel));
                        if let Err(label) = result {
                            post_fast(
                                hwnd_raw,
                                &tx,
                                FastEvent::Finish {
                                    req_id,
                                    state: AgentState::Failed,
                                    tone: ArrowTone::Error,
                                    hide_after_ms: 3000,
                                    log: label.clone(),
                                    label,
                                },
                            );
                            return;
                        }
                    }
                    if let Some(t) = launched {
                        if mode == Mode::Drive {
                            let _ = t.activate(&cancel);
                        }
                        post_fast(
                            hwnd_raw,
                            &tx,
                            FastEvent::Target {
                                req_id,
                                target: t,
                                kind: action.kind,
                            },
                        );
                    }
                    let msg = if win_found.is_profile_picker {
                        format!("{} profile picker open", action.subject)
                    } else {
                        format!("Opened {}", action.subject)
                    };
                    post_fast(
                        hwnd_raw,
                        &tx,
                        FastEvent::MoveToWindow {
                            req_id,
                            bounds: win_found.bounds,
                            label: msg.clone(),
                            tone: ArrowTone::Idle,
                            final_state: AgentState::Completed,
                            hide_after_ms: 1700,
                            log: format!("Done: {msg} [{}]", win_found.source),
                        },
                    );
                } else {
                    let label = format!("{} launched, but window verification timed out", action.subject);
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    if let Some(tb) = win::ground::locate_taskbar_button(&titles) {
                        post_fast(
                            hwnd_raw,
                            &tx,
                            FastEvent::MoveToWindow {
                                req_id,
                                bounds: tb.bounds,
                                label: label.clone(),
                                tone: ArrowTone::Error,
                                final_state: AgentState::Failed,
                                hide_after_ms: 3000,
                                log: label,
                            },
                        );
                    } else {
                        post_fast(
                            hwnd_raw,
                            &tx,
                            FastEvent::Finish {
                                req_id,
                                state: AgentState::Failed,
                                label: label.clone(),
                                tone: ArrowTone::Error,
                                hide_after_ms: 3000,
                                log: label,
                            },
                        );
                    }
                }
            }
        }
    });
}

fn drain_fast_events(ui: &mut Ui) {
    while let Ok(ev) = ui.fast_rx.try_recv() {
        if !ui.fsm.state().is_active() {
            continue;
        }
        match ev {
            FastEvent::Target { req_id, target, kind } => {
                if req_id == ui.active_req {
                    ui.session.after_action(target, &kind);
                    ui.front = ui.session.last_active_hwnd.as_ref().map(|t| t.hwnd);
                }
            }
            FastEvent::Answer { req_id, result } => {
                if req_id == ui.active_req && !ui.request_cancel.load(Ordering::Acquire) {
                    match result {
                        Ok(answer) => {
                            request_event(ui, ToUi::Say(answer.clone()));
                            complete_request(ui, &answer);
                        }
                        Err(error) => fail_request(ui, error),
                    }
                }
            }
            FastEvent::State {
                req_id,
                state,
                label,
                tone,
            } => {
                if !ui.fsm.transition(req_id, state, Some(&label)) {
                    continue;
                }
                diagnostic_event(ui, json!({"event":state.as_str()}));
                set_status(ui, &label, tone, None);
            }
            FastEvent::MoveToWindow {
                req_id,
                bounds,
                label,
                tone,
                final_state,
                hide_after_ms,
                log,
            } => {
                if !ui.fsm.transition(req_id, final_state, Some(&label)) {
                    continue;
                }
                if final_state == AgentState::Failed {
                    let fatal = is_fatal_session_error(&label);
                    if fatal {
                        ui.queue.clear();
                    }
                    note_failure(ui, fatal);
                } else {
                    ui.consecutive_failures = 0;
                    schedule_listen_cooldown(ui, POST_COMPLETE_COOLDOWN);
                }
                diagnostic_event(ui, json!({"event":final_state.as_str(),"result":label,"message":log}));
                set_status(ui, &label, tone, Some(hide_after_ms));
                push_log(ui, log);
                show_target_highlight(ui, bounds, hide_after_ms);
                if ui.settings.visual.sound_effects && final_state == AgentState::Completed {
                    #[link(name = "user32")]
                    unsafe extern "system" {
                        fn MessageBeep(utype: u32) -> i32;
                    }
                    unsafe {
                        let _ = MessageBeep(0);
                    }
                }
                let pt = window_ack_point(bounds);
                glide_arrow_to(ui, pt.x, pt.y, &label, tone, hide_after_ms);
            }
            FastEvent::Finish {
                req_id,
                state,
                label,
                tone,
                hide_after_ms,
                log,
            } => {
                if !ui.fsm.transition(req_id, state, Some(&label)) {
                    continue;
                }
                if state == AgentState::Failed {
                    let fatal = is_fatal_session_error(&label);
                    if fatal {
                        ui.queue.clear();
                    }
                    note_failure(ui, fatal);
                } else if matches!(label.as_str(), "Close cancelled" | "Typing cancelled")
                    || label.starts_with("Notepad is waiting")
                {
                    ui.queue.clear();
                    schedule_listen_cooldown(ui, POST_COMPLETE_COOLDOWN);
                } else {
                    ui.consecutive_failures = 0;
                    schedule_listen_cooldown(ui, POST_COMPLETE_COOLDOWN);
                }
                diagnostic_event(ui, json!({"event":state.as_str(), "result":label, "message":log}));
                set_status(ui, &label, tone, Some(hide_after_ms));
                push_log(ui, log);
            }
        }
    }
}

fn stop_request(ui: &mut Ui) {
    ui.auto_paused = true;
    end_session(ui);
    ui.queue.clear();
    abort_request(ui);
    let _ = ui.worker.send(ToWorker::Stop);
    diagnostic_event(ui, json!({"event":"cancelled"}));
    draw_ink(ui, app::Ink::Clear);
    ui.active_req = ui.fsm.cancel(Some("Stopped"));
    set_status(ui, "Interrupted", ArrowTone::Idle, Some(1500));
}

fn route_request(ui: &mut Ui, text: String, pointer: voice::Pointer, spoken: bool) {
    if !text.chars().any(char::is_alphanumeric) {
        complete_request(ui, "Ready");
        return;
    }
    if let Some(command) = jarvis::listening_command(&text) {
        lifecycle(ui, command);
        if command == jarvis::ListeningCommand::Silence && ui.fsm.state() == AgentState::Transcribing {
            complete_request(ui, "Speech stopped");
        }
        return;
    }
    let active_target = desktop::Target::front().or_else(|| ui.session.last_active_hwnd.clone().filter(|t| t.live()));
    let active_exe = active_target.as_ref().map(|t| t.exe.clone());
    let active_site = active_target.as_ref().and_then(win::browser::detect_active_site);
    if matches!(ui.settings.mode, Mode::Background | Mode::Drive)
        && ui.settings.private.trim().is_empty()
        && let Some(action) = (spoken && ui.session.last_opened_app.as_deref() == Some("notepad"))
            .then(|| jarvis::spoken_digits(&text))
            .flatten()
            .filter(|_| {
                ui.session
                    .last_active_hwnd
                    .as_ref()
                    .is_some_and(|t| t.exe == "notepad" && desktop::Target::front().as_ref() == Some(t))
            })
            .or_else(|| jarvis::match_fast_with_context(&text, active_exe.as_deref(), active_site))
    {
        diagnostic_event(
            ui,
            json!({"event":"intent_recognized", "intent":format!("{:?}", action.kind)}),
        );
        let label = format!("Finding {}…", action.subject);
        ui.fsm.transition(ui.active_req, AgentState::Locating, Some(&label));
        set_status(ui, &label, ArrowTone::Thinking, None);
        run_fast_action(ui, action);
        return;
    }
    if let Some(spoken) = jarvis::arithmetic_reply(&text, spoken) {
        request_event(ui, ToUi::Say(spoken.clone()));
        complete_request(ui, &spoken);
        return;
    }
    if crate::router::is_text_only_qa(&text) && !ui.settings.model.starts_with("fake:") {
        let candidates = match resolve_text_candidates(&ui.settings) {
            Ok(c) => c,
            Err(err) => {
                diagnostic_event(ui, json!({"event":"provider_unavailable","route":"TextOnlyQA"}));
                fail_request(ui, err);
                return;
            }
        };
        let free_tier = ui.settings.free_tier_only;
        diagnostic_event(ui, json!({"event":"intent_recognized","intent":"TextOnlyQA"}));
        ui.fsm
            .transition(ui.active_req, AgentState::Reasoning, Some("Thinking…"));
        ui.fsm
            .set_deadline(super::text_qa::TOTAL, "Text Q&A exceeded 25 seconds");
        set_status(ui, "Thinking…", ArrowTone::Thinking, None);
        let req_id = ui.active_req;
        let main_raw = ui.main.0 as isize;
        let fast_tx = ui.fast_tx.clone();
        let cancel = ui.request_cancel.clone();
        std::thread::spawn(move || {
            let result = super::text_qa::answer_candidates(&candidates, &text, free_tier, &cancel);
            if !cancel.load(Ordering::Acquire) {
                post_fast(main_raw, &fast_tx, FastEvent::Answer { req_id, result });
            }
        });
        return;
    }
    if !ui.settings.model.starts_with("fake:")
        && let Err(err) = resolve_desktop_model(&ui.settings)
    {
        diagnostic_event(ui, json!({"event":"provider_unavailable","route":"Brain"}));
        fail_request(ui, err);
        return;
    }
    diagnostic_event(ui, json!({"event":"intent_recognized","intent":"Brain task"}));
    ui.fsm
        .transition(ui.active_req, AgentState::Reasoning, Some("Preparing brain request…"));
    ui.fsm
        .set_deadline(super::text_qa::TOTAL, "Brain request startup timed out");
    // Only desktop follow-ups need local context. Keep raw titles, document
    // text, URLs, and past prompts out of the model and out of telemetry.
    let text = if ui.settings.private.is_empty() && router::needs_desktop_context(&text) {
        let turns = ui
            .fsm
            .records()
            .iter()
            .rev()
            .filter(|r| !r.command.trim().is_empty())
            .take(5)
            .map(|r| router::turn_summary(&r.command, r.outcome))
            .collect::<Vec<_>>();
        let foreground = ui
            .session
            .last_active_hwnd
            .as_ref()
            .filter(|t| t.live())
            .map(|t| t.description());
        router::desktop_request(
            &text,
            foreground.as_deref(),
            ui.session.last_opened_app.as_deref(),
            &turns,
        )
    } else {
        text
    };
    let _ = ui.worker.send(ToWorker::Target(ui.front));
    if ui
        .worker
        .send(ToWorker::Task {
            id: ui.active_req,
            text,
            pointer,
            cancel: ui.request_cancel.clone(),
        })
        .is_err()
    {
        fail_request(ui, "Brain worker is unavailable".into());
        return;
    }
    set_status(ui, "Preparing brain request…", ArrowTone::Thinking, None);
}

fn lifecycle(ui: &mut Ui, command: jarvis::ListeningCommand) {
    use jarvis::ListeningCommand::*;
    match command {
        Listen => {
            arm_session(ui);
            start_voice(ui, VoiceTest::Command, false);
        }
        Silence => {
            ui.speech_cancel.store(true, Ordering::Release);
            ui.speech_pending = 0;
            ui.voice_event["playing"] = json!(false);
            if ui.fsm.state() == AgentState::Speaking {
                complete_request(ui, "Speech stopped");
            } else if !ui.fsm.state().is_active() {
                set_status(ui, "Speech stopped", ArrowTone::Idle, Some(900));
            } else {
                sync_server(ui);
            }
        }
        CancelTask => {
            // Cancel only the active task while keeping the conversational session alive.
            ui.queue.clear();
            abort_request(ui);
            let _ = ui.worker.send(ToWorker::Stop);
            diagnostic_event(ui, json!({"event":"cancelled", "scope":"task"}));
            draw_ink(ui, app::Ink::Clear);
            ui.active_req = ui.fsm.cancel(Some("Task cancelled"));
            arm_session(ui);
            set_status(ui, "Task cancelled — listening", ArrowTone::Idle, Some(1200));
        }
        Stop | Sleep | EndSession => {
            stop_request(ui);
            if command == Sleep {
                set_status(ui, "Listening paused", ArrowTone::Idle, Some(1200));
            } else if command == EndSession {
                set_status(ui, "Session ended", ArrowTone::Idle, Some(1200));
            }
        }
    }
}

fn run_queued(ui: &mut Ui) {
    if !ui.settings.control_enabled || ui.speech_pending > 0 {
        return;
    }
    if ui.fsm.state().is_active()
        && !(ui.talking.is_some() && matches!(ui.voice_test, VoiceTest::Wake | VoiceTest::HandsFree))
    {
        return;
    }
    if let Some(text) = ui.queue.pop_front() {
        note_front(ui);
        let id = begin_request(ui, "text", &text, AgentState::Reasoning, "Preparing request…");
        ui.voice_event = json!({"request_id":id});
        draw_ink(ui, app::Ink::Clear);
        push_log(ui, format!("> {text}"));
        route_request(ui, text, None, false);
    }
}

fn drain_actions(ui: &mut Ui) {
    while let Ok(action) = ui.actions.try_recv() {
        match action {
            UiAction::Save { settings, key } => apply_settings(ui, settings, key),
            UiAction::Task(text) => {
                if let Some(command) = jarvis::listening_command(&text) {
                    lifecycle(ui, command);
                    continue;
                }
                if !ui.settings.control_enabled {
                    push_log(ui, "Screen & App Control is off. Enable it in Permissions.".into());
                    set_status(ui, "Control is off", ArrowTone::Error, Some(2600));
                    continue;
                }
                if ui.queue.len() >= 16 {
                    push_log(
                        ui,
                        "Command queue full. Wait for the current request or press Stop.".into(),
                    );
                    continue;
                }
                ui.queue.push_back(text);
                run_queued(ui);
            }
            UiAction::ToggleTalk => toggle_talk(ui),
            UiAction::LiveTalk => {
                if !ui.settings.voice_enabled || !router::gemini_spec(&ui.settings.live_model, "gemini-live") {
                    push_log(
                        ui,
                        "Enable microphone input and configure a Gemini Live model first.".into(),
                    );
                    continue;
                }
                let id = begin_request(ui, "voice", "", AgentState::Initializing, "Preparing Gemini Live…");
                ui.voice_event = json!({"request_id": id});
                ui.fsm
                    .set_deadline(Duration::from_secs(55), "Gemini Live startup timed out");
                if ui
                    .worker
                    .send(ToWorker::Live {
                        id,
                        cancel: ui.request_cancel.clone(),
                        playback: ui.playback.clone(),
                    })
                    .is_err()
                {
                    fail_request(ui, "Brain worker is unavailable".into());
                }
            }
            UiAction::Stop => stop_request(ui),
            UiAction::ClearHistory => {
                stop_request(ui);
                ui.history.clear();
                ui.fsm.clear_records();
                ui.voice_event = json!({});
                ui.front = None;
                ui.session = desktop::Session::default();
                set_status(ui, "History cleared", ArrowTone::Idle, Some(1200));
            }
            UiAction::VoiceTest(test) => match test.as_str() {
                "devices" => refresh_inputs(ui.post.clone()),
                "mic" => start_voice(ui, VoiceTest::Microphone, true),
                "vad" => start_voice(ui, VoiceTest::Activity, false),
                "recognition" => start_voice(ui, VoiceTest::Recognition, true),
                "pipeline" => start_voice(ui, VoiceTest::Pipeline, false),
                "manual" => start_voice(ui, VoiceTest::Pipeline, true),
                "probe" => start_voice(ui, VoiceTest::Provider, true),
                "ai" => start_voice(ui, VoiceTest::Ai, true),
                "tts" => {
                    let id = begin_request(ui, "voice_test", "", AgentState::Speaking, "Testing text-to-speech…");
                    ui.voice_event = json!({"request_id":id});
                    enqueue_speech(ui, super::speaker::TEST_PHRASE.into(), true);
                }
                _ => {}
            },
        }
    }
}

fn request_event(ui: &mut Ui, event: ToUi) {
    match event {
        ToUi::Status(s) if !matches!(s.as_str(), "Ready" | "Listening" | "Paused") => {
            set_status(ui, &s, ArrowTone::Thinking, None);
        }
        ToUi::Say(text) => {
            diagnostic_event(ui, json!({"event":"brain_reply","reply":text}));
            push_log(ui, text.clone());
            if ui.settings.speak {
                enqueue_speech(ui, text, false);
            }
        }
        ToUi::Point(at, line) => {
            diagnostic_event(ui, json!({"event":"action_execution"}));
            show_point(ui, at, line);
        }
        ToUi::Consent { text, reply } => {
            ui.fsm
                .set_deadline(Duration::from_secs(305), "Brain sharing consent expired");
            diagnostic_event(ui, json!({"event":"consent_prompt"}));
            set_status(ui, "Confirm AI sharing in popup…", ArrowTone::Thinking, None);
            // A modal MessageBox holds Ui borrowed. That prevents the watchdog
            // and the emergency stop from running in its nested message loop.
            show_confirm_ex(ui, text, 300.0, true, reply);
        }
        ToUi::Confirm {
            summary,
            seconds,
            reply,
        } => show_confirm_ex(ui, summary, seconds, false, reply),
        ToUi::Ink(ink) => draw_ink(ui, ink),
        _ => {}
    }
}

fn refresh_inputs(report: Arc<dyn Fn(ToUi) + Send + Sync>) {
    std::thread::spawn(move || {
        let result = match voice::devices(windows::Win32::Media::Audio::eCapture) {
            Ok(devices) => json!({"devices":devices}),
            Err(e) => json!({"error":format!("Could not list recording devices: {e}")}),
        };
        let mut result = result;
        match voice::devices(windows::Win32::Media::Audio::eRender) {
            Ok(devices) => result["outputs"] = json!(devices),
            Err(error) => result["output_error"] = json!(format!("Could not list speakers: {error}")),
        }
        report(ToUi::Microphones(result));
    });
}

fn drain_worker(ui: &mut Ui) {
    while let Ok(m) = ui.from_worker.try_recv() {
        match m {
            ToUi::Voice { id, event }
                if id == ui.active_req
                    && (ui.fsm.state().is_active()
                        || matches!(
                            event["event"].as_str(),
                            Some("tts_ready" | "tts_fallback" | "tts_error" | "playback_started" | "playback_finished")
                        )) =>
            {
                match event["event"].as_str() {
                    Some("live_ready") => {
                        ui.fsm
                            .transition(id, AgentState::Listening, Some("Gemini Live is listening"));
                        ui.fsm
                            .set_deadline(Duration::from_secs(75), "Gemini Live voice turn timed out");
                        set_status(ui, "Gemini Live is listening", ArrowTone::Listening, None);
                    }
                    Some("live_transcript" | "live_reply") => {
                        if let Some(text) = event["text"].as_str() {
                            let prefix = if event["event"] == "live_transcript" {
                                "> "
                            } else {
                                "Gemini Live: "
                            };
                            push_log(ui, format!("{prefix}{text}"));
                        }
                    }
                    _ => voice_update(ui, event),
                }
            }
            ToUi::Request { id, update } if id == ui.active_req && ui.fsm.state().is_active() => match update {
                RequestUpdate::Stage(stage) => {
                    if stage == "brain_response" && ui.voice_event["request_id"] == json!(id) {
                        if ui.voice_event["brain_responded"] == json!(true) {
                            continue;
                        }
                        ui.voice_event["brain_responded"] = json!(true);
                    }
                    diagnostic_event(ui, json!({"event":stage}));
                    match stage {
                        "brain_starting" => ui
                            .fsm
                            .set_deadline(super::text_qa::TOTAL, "Brain subprocess startup timed out"),
                        "connecting" => ui
                            .fsm
                            .set_deadline(Duration::from_secs(15), "Brain IPC handshake timed out"),
                        "request_submitted" => {
                            ui.fsm.transition(id, AgentState::Reasoning, None);
                            ui.fsm
                                .set_deadline(super::text_qa::TOTAL, "Brain request exceeded 25 seconds");
                            set_status(ui, "Thinking…", ArrowTone::Thinking, None);
                        }
                        "provider_fallback" => {
                            set_status(ui, "Trying the fallback provider…", ArrowTone::Thinking, None);
                        }
                        "live_starting" => {
                            ui.fsm
                                .set_deadline(Duration::from_secs(25), "Gemini Live startup timed out");
                            set_status(ui, "Connecting to Gemini Live…", ArrowTone::Thinking, None);
                        }
                        _ => {}
                    }
                }
                RequestUpdate::Event(event) => request_event(ui, *event),
                RequestUpdate::Done(title) => {
                    push_log(ui, format!("Done: {title}"));
                    complete_request(ui, "Done");
                }
                RequestUpdate::Failed(e) => fail_request(ui, e),
            },
            ToUi::Line(line) => push_log(ui, line),
            ToUi::Microphones(inputs) => ui.server.update(|s| s.inputs = inputs),
            _ => {}
        }
    }
}

// ------------------------------------------------ tray, confirm, overlay, ink

fn wide(s: &str) -> HSTRING {
    HSTRING::from(s)
}

fn item(parent: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(Some(parent), id) }.unwrap_or_default()
}

fn set_text(parent: HWND, id: i32, text: &str) {
    unsafe {
        let _ = SetWindowTextW(item(parent, id), &wide(text));
    }
}

fn message_box(owner: HWND, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(Some(owner), &wide(text), w!("ARGUS"), style | MB_SETFOREGROUND) }
}

fn confirm_target_still_valid(origin: Option<isize>, current: Option<isize>) -> bool {
    match (origin, current) {
        (Some(o), Some(c)) if o != 0 && o == c => true,
        _ => false,
    }
}

fn answer_confirm(ui: &mut Ui, approved: bool) {
    let origin = ui.confirm_origin_hwnd.take();
    let global = std::mem::take(&mut ui.confirm_is_global);
    if let Some((reply, until)) = ui.pending.take() {
        let now_front = unsafe { GetForegroundWindow() }.0 as isize;
        let current = (now_front != 0).then_some(now_front);
        let focus_ok = !approved
            || global
            || confirm_target_still_valid(origin, current)
            || (origin.is_some() && now_front == ui.confirm.0 as isize);
        if approved && !focus_ok {
            push_log(
                ui,
                "Permission cancelled because the target window lost focus.".to_string(),
            );
            set_status(ui, "Target changed — action cancelled", ArrowTone::Error, Some(2600));
        }
        let _ =
            reply.send(approved && focus_ok && Instant::now() < until && !ui.request_cancel.load(Ordering::Acquire));
    }
    unsafe {
        let _ = KillTimer(Some(ui.main), TIMER_COUNTDOWN);
        let _ = ShowWindow(ui.confirm, SW_HIDE);
    }
}

fn countdown_tick(ui: &mut Ui) {
    let Some((_, until)) = &ui.pending else { return };
    let left = until.saturating_duration_since(Instant::now()).as_secs_f64();
    if left <= 0.0 {
        return answer_confirm(ui, false);
    }
    set_text(
        ui.confirm,
        ID_COUNTDOWN,
        &format!("Cancels in {} s", left.ceil() as u64),
    );
}

fn show_confirm(ui: &mut Ui, summary: String, seconds: f64, reply: Sender<bool>) {
    show_confirm_ex(ui, summary, seconds, false, reply);
}

fn show_confirm_ex(ui: &mut Ui, summary: String, seconds: f64, is_global: bool, reply: Sender<bool>) {
    if let Some((old, _)) = ui.pending.take() {
        let _ = old.send(false);
    }
    set_text(
        ui.confirm,
        ID_STATUS,
        &summary.replace("\r\n", "\n").replace('\n', "\r\n"),
    );
    let front = unsafe { GetForegroundWindow() }.0 as isize;
    ui.confirm_is_global = is_global;
    ui.confirm_origin_hwnd =
        (front != 0 && front != ui.confirm.0 as isize && front != ui.main.0 as isize).then_some(front);
    ui.pending = Some((reply, Instant::now() + Duration::from_secs_f64(seconds)));
    countdown_tick(ui);
    unsafe {
        let _ = ShowWindow(ui.confirm, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            ui.confirm,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        SetTimer(Some(ui.main), TIMER_COUNTDOWN, 200, None);
    }
}

fn show_point(ui: &mut Ui, at: Option<[f64; 2]>, line: String) {
    ui.point = at.map(|p| (p, line.clone()));
    if let Some([x, y]) = at {
        let short = line.chars().take(28).collect::<String>();
        glide_arrow_to(ui, x, y, &short, ArrowTone::Thinking, 1800);
    }
    unsafe {
        let _ = ShowWindow(ui.overlay, SW_HIDE);
    }
}

fn tray_menu(main: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_TALK, w!("Start / Stop Listening"));
        let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_SETTINGS, w!("Open Settings"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, ID_TRAY_QUIT, w!("Quit"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(main);
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, Some(0), main, None).0 as usize;
        let _ = DestroyMenu(menu);
        match chosen {
            ID_TRAY_TALK => {
                with_ui(toggle_talk);
            }
            ID_TRAY_SETTINGS => {
                with_ui(|ui| settings_ui::open_window(&format!("{}settings.html", ui.server.url)));
            }
            ID_TRAY_QUIT => {
                let _ = DestroyWindow(main);
            }
            _ => {}
        }
    }
}

extern "system" fn main_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_WAKE => {
            with_ui(drain_worker);
            with_ui(run_queued);
            LRESULT(0)
        }
        WM_UI_ACTION => {
            with_ui(drain_actions);
            LRESULT(0)
        }
        WM_FAST_EVENT => {
            with_ui(drain_fast_events);
            with_ui(run_queued);
            LRESULT(0)
        }
        WM_DOCK_ACTION => {
            match wp.0 {
                0 => {
                    with_ui(toggle_talk);
                }
                5 | 6 => {
                    with_ui(|ui| {
                        let (right_x, center_y) = win::dock_host::dock_anchor_pos();
                        let w = 820;
                        let h = 620;
                        let x = (right_x - w).max(8);
                        let y = (center_y - h / 2).max(24);
                        settings_ui::open_positioned(&format!("{}settings.html", ui.server.url), w, h, Some((x, y)));
                    });
                }
                _ => {
                    // Icons 1..=4 (Calendar, Gmail, GitHub, PDF Notes) are Phase 8 MCP previews.
                    // Never lock the dock in purple Working/waveform state for unbuilt icons.
                }
            }
            LRESULT(0)
        }
        WM_TRAY => {
            match lp.0 as u32 {
                WM_LBUTTONUP => {
                    with_ui(|ui| settings_ui::open_window(&format!("{}settings.html", ui.server.url)));
                }
                WM_RBUTTONUP => tray_menu(h),
                _ => {}
            }
            LRESULT(0)
        }
        WM_HOTKEY if wp.0 as i32 == HOTKEY_TALK => {
            with_ui(toggle_talk);
            LRESULT(0)
        }
        WM_TIMER => {
            match wp.0 {
                TIMER_TALK => with_ui(talk_poll),
                TIMER_COUNTDOWN => with_ui(countdown_tick),
                TIMER_ARROW_HIDE => with_ui(|ui| {
                    unsafe {
                        let _ = KillTimer(Some(ui.main), TIMER_ARROW_HIDE);
                    }
                    if ui.talking.is_none() && ui.arrow_traj.is_none() && !ui.fsm.state().is_active() {
                        ui.fsm.settle_idle();
                        hide_arrow(ui);
                        set_status(ui, "Ready", ArrowTone::Idle, None);
                    }
                }),
                TIMER_ARROW_ANIM => with_ui(arrow_anim_tick),
                TIMER_WAVE => with_ui(|ui| {
                    if ui.talking.is_some() {
                        ui.wave_phase += 0.55;
                        let pos = ui.arrow_pos;
                        render_arrow_at(ui, (pos.x, pos.y));
                        sync_server(ui);
                    } else {
                        unsafe {
                            let _ = KillTimer(Some(ui.main), TIMER_WAVE);
                        }
                    }
                }),
                TIMER_HIGHLIGHT_HIDE => with_ui(|ui| unsafe {
                    let _ = KillTimer(Some(ui.main), TIMER_HIGHLIGHT_HIDE);
                    let _ = ShowWindow(ui.highlight, SW_HIDE);
                }),
                TIMER_WATCHDOG => with_ui(|ui| {
                    let stops = win::monitor::escape_stops();
                    let presses = win::monitor::escape_presses();
                    if stops != ui.escape_stops {
                        ui.escape_stops = stops;
                        // A Drive typing guard may already have reported an error
                        // after the first Esc. Double Esc still disarms hands-free.
                        stop_request(ui);
                    } else if presses != ui.escape_presses && ui.speech_pending > 0 {
                        lifecycle(ui, jarvis::ListeningCommand::Silence);
                    }
                    ui.escape_presses = presses;
                    if let Some(msg) = ui.fsm.check_timeout(Instant::now()) {
                        fail_request(ui, msg);
                    } else if ui.fsm.state().is_active() {
                        sync_server(ui);
                    } else if !ui.queue.is_empty() {
                        run_queued(ui);
                    } else if ui.settings.voice_enabled
                        && !ui.auto_paused
                        && ui.talking.is_none()
                        && ui.speech_pending == 0
                        && Instant::now() >= ui.listen_after
                    {
                        if let Some(deadline) = ui.session_until {
                            if Instant::now() >= deadline {
                                end_session(ui);
                                set_status(ui, "Standby", ArrowTone::Idle, Some(900));
                            } else {
                                start_voice(ui, VoiceTest::HandsFree, false);
                            }
                        } else {
                            match ui.settings.listen_mode.as_str() {
                                "wake" => start_voice(ui, VoiceTest::Wake, false),
                                "continuous" => start_voice(ui, VoiceTest::HandsFree, false),
                                _ => {}
                            }
                        }
                    }
                }),
                _ => None,
            };
            LRESULT(0)
        }
        WM_DESTROY => {
            with_ui(|ui| {
                abort_request(ui);
                let _ = ui.worker.send(ToWorker::Quit);
                answer_confirm(ui, false);
            });
            unsafe {
                let nid = NOTIFYICONDATAW {
                    cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: h,
                    uID: 1,
                    ..Default::default()
                };
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

extern "system" fn arrow_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_LBUTTONUP => {
            with_ui(toggle_talk);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

extern "system" fn confirm_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_COMMAND => {
            let id = (wp.0 & 0xFFFF) as i32;
            if matches!(id, ID_NOW | ID_CANCEL) && lp.0 != 0 && (wp.0 >> 16) == 0 {
                with_ui(|ui| answer_confirm(ui, id == ID_NOW));
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            with_ui(|ui| answer_confirm(ui, false));
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

extern "system" fn overlay_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg != WM_PAINT {
        return unsafe { DefWindowProcW(h, msg, wp, lp) };
    }
    let label = with_ui(|ui| ui.point.as_ref().map(|(_, l)| l.clone()))
        .flatten()
        .unwrap_or_default();
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        let key = CreateSolidBrush(KEY);
        FillRect(dc, &ps.rcPaint, key);
        let dot = CreateSolidBrush(COLORREF(0x00F5_8A3B));
        let old = SelectObject(dc, dot.into());
        let _ = Ellipse(dc, 4, 4, 24, 24);
        SelectObject(dc, old);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x0000_0000));
        let font = GetStockObject(DEFAULT_GUI_FONT);
        SelectObject(dc, font);
        let text: Vec<u16> = label.chars().take(48).collect::<String>().encode_utf16().collect();
        let _ = TextOutW(dc, 30, 8, &text);
        let _ = DeleteObject(key.into());
        let _ = DeleteObject(dot.into());
        let _ = EndPaint(h, &ps);
    }
    LRESULT(0)
}

fn freefall_icon(size: i32) -> HICON {
    let px = app::icon_pixels(size as u32);
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let mut bits = std::ptr::null_mut();
        let Ok(color) = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            return LoadIconW(None, IDI_APPLICATION).unwrap_or_default();
        };
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits as *mut u32, px.len());
        let mask = CreateBitmap(size, size, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: true.into(),
            hbmMask: mask,
            hbmColor: color,
            ..Default::default()
        });
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon.unwrap_or_else(|_| LoadIconW(None, IDI_APPLICATION).unwrap_or_default())
    }
}

fn virtual_screen() -> [i32; 4] {
    unsafe {
        [
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        ]
    }
}

fn draw_ink(ui: &mut Ui, ink: app::Ink) {
    match ink {
        app::Ink::Clear => ui.inks.clear(),
        other => ui.inks.push(other),
    }
    let [x, y, w, h] = virtual_screen();
    unsafe {
        if ui.inks.is_empty() {
            let _ = ShowWindow(ui.ink, SW_HIDE);
        } else {
            let _ = SetWindowPos(ui.ink, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(ui.ink), None, true);
        }
    }
}

extern "system" fn ink_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg != WM_PAINT {
        return unsafe { DefWindowProcW(h, msg, wp, lp) };
    }
    let inks = with_ui(|ui| ui.inks.clone()).unwrap_or_default();
    let [ox, oy, _, _] = virtual_screen();
    let p = |q: [f64; 2]| (q[0] as i32 - ox, q[1] as i32 - oy);
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        let key = CreateSolidBrush(KEY);
        FillRect(dc, &ps.rcPaint, key);
        let pen = CreatePen(PS_SOLID, 4, COLORREF(0x00F5_8A3B));
        let old_pen = SelectObject(dc, pen.into());
        let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        for ink in &inks {
            match *ink {
                app::Ink::Circle { center, radius } => {
                    let ((x, y), r) = (p(center), radius as i32);
                    let _ = Ellipse(dc, x - r, y - r, x + r, y + r);
                }
                app::Ink::Arrow { from, to } => {
                    let ((x1, y1), (x2, y2)) = (p(from), p(to));
                    let _ = MoveToEx(dc, x1, y1, None);
                    let _ = LineTo(dc, x2, y2);
                    let back = ((y1 - y2) as f64).atan2((x1 - x2) as f64);
                    for turn in [-0.52, 0.52] {
                        let a = back + turn;
                        let _ = MoveToEx(dc, x2, y2, None);
                        let _ = LineTo(dc, x2 + (14.0 * a.cos()) as i32, y2 + (14.0 * a.sin()) as i32);
                    }
                }
                app::Ink::Highlight { rect } => {
                    let (x, y) = p([rect[0], rect[1]]);
                    let _ = Rectangle(dc, x, y, x + rect[2] as i32, y + rect[3] as i32);
                }
                app::Ink::Clear => {}
            }
        }
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        let _ = DeleteObject(pen.into());
        let _ = DeleteObject(key.into());
        let _ = EndPaint(h, &ps);
    }
    LRESULT(0)
}

fn apply_dark_frame(h: HWND) {
    unsafe {
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            size_of::<i32>() as u32,
        );
        let round = DWMWCP_ROUND.0;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const _,
            size_of::<i32>() as u32,
        );
        let caption: u32 = 0x0017_110F;
        let _ = DwmSetWindowAttribute(
            h,
            DWMWA_CAPTION_COLOR,
            &caption as *const _ as *const _,
            size_of::<u32>() as u32,
        );
        // Native Windows 11 Mica backdrop (DWMWA_SYSTEMBACKDROP_TYPE = 38, DWMSBT_MAINWINDOW = 2).
        let mica: i32 = 2;
        let _ = DwmSetWindowAttribute(
            h,
            windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(38),
            &mica as *const _ as *const _,
            size_of::<i32>() as u32,
        );
    }
}

fn register(name: PCWSTR, proc_: WNDPROC, background: HBRUSH) -> Result<(), String> {
    unsafe {
        let instance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let class = WNDCLASSW {
            lpfnWndProc: proc_,
            hInstance: instance.into(),
            lpszClassName: name,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: background,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err("window class".into());
        }
    }
    Ok(())
}

fn create_win(
    ex: WINDOW_EX_STYLE,
    class: PCWSTR,
    title: &str,
    style: WINDOW_STYLE,
    r: [i32; 4],
    owner: Option<HWND>,
    exclude_from_capture: bool,
) -> Result<HWND, String> {
    let h = unsafe {
        CreateWindowExW(
            ex,
            class,
            &wide(title),
            style,
            r[0],
            r[1],
            r[2],
            r[3],
            owner,
            None,
            None,
            None,
        )
    }
    .map_err(|e| e.to_string())?;
    if exclude_from_capture {
        unsafe {
            let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
        }
    }
    Ok(h)
}

fn install_panic_log() {
    std::panic::set_hook(Box::new(|info| {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            let path = PathBuf::from(dir).join("ARGUS").join("app-error.log");
            let _ = path.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(&path, format!("{info}\n"));
        }
    }));
}

pub fn run() -> i32 {
    install_panic_log();
    match run_inner() {
        Ok(()) => 0,
        Err(e) => {
            unsafe { MessageBoxW(None, &wide(&e), w!("ARGUS"), MB_ICONERROR) };
            1
        }
    }
}

fn run_inner() -> Result<(), String> {
    win::init()?;
    if let Ok(existing) = unsafe { FindWindowW(w!("FreefallMain"), w!("ARGUS")) } {
        // Trigger a quick ping / show message on existing instance if already running.
        unsafe {
            let _ = PostMessageW(Some(existing), WM_TRAY, WPARAM(0), LPARAM(WM_LBUTTONUP as isize));
        }
        return Ok(());
    }
    let settings = load_settings();
    register(w!("FreefallMain"), Some(main_proc), HBRUSH::default())?;
    register(w!("FreefallArrow"), Some(arrow_proc), HBRUSH::default())?;
    register(w!("FreefallConfirm"), Some(confirm_proc), HBRUSH::default())?;
    register(w!("FreefallCompanion"), Some(overlay_proc), HBRUSH::default())?;
    register(w!("FreefallInk"), Some(ink_proc), HBRUSH::default())?;

    // Hidden host window: owns the tray icon, global hotkey, and message loop (NO dialog box!).
    let main = create_win(
        WS_EX_TOOLWINDOW,
        w!("FreefallMain"),
        "ARGUS",
        WS_POPUP,
        [0, 0, 0, 0],
        None,
        false,
    )?;

    // Sleek per-pixel alpha Arrow HUD (no border, no titlebar, click-through!).
    let arrow = create_win(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        w!("FreefallArrow"),
        "",
        WS_POPUP,
        [0, 0, 260, 64],
        None,
        false, // visible in screenshots too!
    )?;

    // Click-through layered target highlight overlay (actual grounded window bounds only).
    let highlight = create_win(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        w!("FreefallArrow"),
        "",
        WS_POPUP,
        [0, 0, 100, 100],
        None,
        true,
    )?;

    let confirm = create_win(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        w!("FreefallConfirm"),
        "ARGUS asks first",
        WS_POPUP | WS_CAPTION | WS_BORDER,
        [120, 120, 580, 300],
        Some(main),
        false,
    )?;
    apply_dark_frame(confirm);
    unsafe {
        let mut client = RECT::default();
        let _ = GetClientRect(confirm, &mut client);
        let cw = (client.right - client.left).max(460);
        let ch = (client.bottom - client.top).max(200);
        let pad = 18;
        let btn_w = 108;
        let btn_h = 36;
        let btn_y = ch - pad - btn_h;
        let edit_h = (btn_y - pad - 14).max(100);
        let _ = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_VSCROLL | WINDOW_STYLE((ES_READONLY | ES_MULTILINE) as u32),
            pad,
            pad,
            cw - pad * 2,
            edit_h,
            Some(confirm),
            Some(HMENU(ID_STATUS as usize as *mut _)),
            None,
            None,
        );
        let _ = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!(""),
            WS_CHILD | WS_VISIBLE,
            pad,
            btn_y + 8,
            (cw - pad * 3 - btn_w * 2 - 12).max(120),
            26,
            Some(confirm),
            Some(HMENU(ID_COUNTDOWN as usize as *mut _)),
            None,
            None,
        );
        let _ = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Cancel"),
            WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            cw - pad - btn_w * 2 - 12,
            btn_y,
            btn_w,
            btn_h,
            Some(confirm),
            Some(HMENU(ID_CANCEL as usize as *mut _)),
            None,
            None,
        );
        let _ = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Allow"),
            WINDOW_STYLE(BS_PUSHBUTTON as u32) | WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            cw - pad - btn_w,
            btn_y,
            btn_w,
            btn_h,
            Some(confirm),
            Some(HMENU(ID_NOW as usize as *mut _)),
            None,
            None,
        );
    }

    let overlay = create_win(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        w!("FreefallCompanion"),
        "",
        WS_POPUP,
        [0, 0, 360, 32],
        None,
        true,
    )?;
    unsafe { SetLayeredWindowAttributes(overlay, KEY, 0, LWA_COLORKEY) }.map_err(|e| e.to_string())?;

    let ink = create_win(
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        w!("FreefallInk"),
        "",
        WS_POPUP,
        virtual_screen(),
        None,
        true,
    )?;
    unsafe { SetLayeredWindowAttributes(ink, KEY, 0, LWA_COLORKEY) }.map_err(|e| e.to_string())?;

    let talk_keys = unsafe {
        if RegisterHotKey(
            Some(main),
            HOTKEY_TALK,
            MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
            VK_SPACE.0 as u32,
        )
        .is_ok()
        {
            "Ctrl+Shift+Space"
        } else if RegisterHotKey(Some(main), HOTKEY_TALK, MOD_CONTROL | MOD_NOREPEAT, VK_SPACE.0 as u32).is_ok() {
            "Ctrl+Space"
        } else {
            "Hotkey unavailable"
        }
    };

    let (to_worker, worker_rx) = mpsc::channel();
    let (to_ui, ui_rx) = mpsc::channel::<ToUi>();
    let (to_action, action_rx) = mpsc::channel::<UiAction>();
    let (fast_tx, fast_rx) = mpsc::channel::<FastEvent>();
    let fsm = StateMachine::new();
    let main_raw = main.0 as isize;
    let post = move |m: ToUi| {
        if to_ui.send(m).is_ok() {
            unsafe {
                let _ = PostMessageW(Some(HWND(main_raw as *mut _)), WM_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    };
    let post_action = move |a: UiAction| {
        if to_action.send(a).is_ok() {
            unsafe {
                let _ = PostMessageW(Some(HWND(main_raw as *mut _)), WM_UI_ACTION, WPARAM(0), LPARAM(0));
            }
        }
    };

    let server = Arc::new(SettingsServer::start(
        UiSnapshot {
            status: "Ready".into(),
            state: fsm.state().as_str().into(),
            talk_keys: talk_keys.to_string(),
            talking: false,
            mic_level: 0.0,
            settings: settings.clone(),
            history: Vec::new(),
            telemetry_json: fsm.telemetry_json(),
            voice: json!({}),
            inputs: json!({}),
        },
        post_action,
    )?);

    let worker_settings = settings.clone();
    let poster: Arc<dyn Fn(ToUi) + Send + Sync> = Arc::new(post.clone());
    let (voice_tx, voice_rx) = mpsc::sync_channel(4);
    refresh_inputs(poster.clone());
    let streaming =
        super::streaming::StreamWorker::new(super::sherpa::provider(&settings.stt).filter(|_| settings.voice_enabled));
    let warm_tts = settings.speak && settings.tts_engine != "windows";
    std::thread::spawn(move || super::speaker::run(voice_rx, warm_tts));
    let worker_thread = std::thread::spawn(move || worker(worker_rx, post, worker_settings));
    // Warm up the brain off the UI thread while the tray and hotkey become ready.
    let _ = to_worker.send(ToWorker::Warmup);

    UI.with(|u| {
        *u.borrow_mut() = Some(Ui {
            main,
            arrow,
            highlight,
            overlay,
            ink,
            inks: Vec::new(),
            confirm,
            worker: to_worker,
            from_worker: ui_rx,
            actions: action_rx,
            fast_rx,
            fast_tx,
            server,
            settings,
            talk_keys: talk_keys.to_string(),
            talking: None,
            request_cancel: Arc::new(AtomicBool::new(false)),
            escape_stops: win::monitor::escape_stops(),
            escape_presses: win::monitor::escape_presses(),
            voice_event: json!({}),
            streaming,
            voice_test: VoiceTest::Command,
            auto_paused: false,
            session_until: None,
            consecutive_failures: 0,
            listen_after: Instant::now(),
            speech_pending: 0,
            voice_pointer: None,
            active_req: 0,
            front: None,
            session: desktop::Session::default(),
            queue: VecDeque::new(),
            voice: voice_tx,
            speech_cancel: Arc::new(AtomicBool::new(false)),
            playback: Arc::new(std::sync::Mutex::new(())),
            post: poster,
            pending: None,
            confirm_origin_hwnd: None,
            confirm_is_global: false,
            point: None,
            arrow_text: format!("Ready · {talk_keys}"),
            arrow_tone: ArrowTone::Idle,
            arrow_pos: {
                let mut cur = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut cur);
                }
                Point2::new(cur.x as f64, cur.y as f64)
            },
            arrow_vel: Point2::new(0.0, 0.0),
            arrow_traj: None,
            motion_metrics: VecDeque::new(),
            wave_phase: 0.0,
            curve_variant: 0,
            fsm,
            last_written_rec: 0,
            status: "Ready".into(),
            history: Vec::new(),
        })
    });
    // Create and show the native Isle obsidian-glass right-edge floating dock
    // (`28×28` orb → `48×240` hover pill, excluded from screen captures).
    win::dock_host::create_dock_window(main, WM_DOCK_ACTION)?;
    with_ui(sync_server);

    // Watchdog timer guarantees the UI can never stay stuck in Thinking/Reasoning.
    unsafe {
        SetTimer(Some(main), TIMER_WATCHDOG, 50, None);
    }

    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: main,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: freefall_icon(GetSystemMetrics(SM_CXSMICON)),
            ..Default::default()
        };
        let tip: Vec<u16> = format!("ARGUS ({talk_keys})").encode_utf16().collect();
        let n = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..n].copy_from_slice(&tip[..n]);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if IsDialogMessageW(confirm, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    let _ = worker_thread.join();
    Ok(())
}
