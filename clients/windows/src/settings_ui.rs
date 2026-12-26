//! Raycast / Apple Intelligence inspired Settings & Telemetry UI served on
//! loopback (`127.0.0.1`) and opened in Edge app-window mode for crisp HiDPI rendering.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use crate::app::{Settings, VisualConfig, VisualPreset};
use freefall_client_core::protocol::Mode;

#[derive(Clone, Debug)]
pub struct UiSnapshot {
    pub status: String,
    pub state: String,
    pub talk_keys: String,
    pub talking: bool,
    pub mic_level: f32,
    pub voice: serde_json::Value,
    pub inputs: serde_json::Value,
    pub settings: Settings,
    pub history: Vec<String>,
    pub telemetry_json: String,
}

#[derive(Debug)]
pub enum UiAction {
    Save { settings: Settings, key: String },
    Task(String),
    ToggleTalk,
    LiveTalk,
    VoiceTest(String),
    Stop,
    ClearHistory,
}

pub struct SettingsServer {
    pub url: String,
    state: Arc<Mutex<UiSnapshot>>,
}

impl SettingsServer {
    pub fn start(initial: UiSnapshot, on_action: impl Fn(UiAction) + Send + Sync + 'static) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("settings ui bind: {e}"))?;
        let addr = listener.local_addr().map_err(|e| format!("settings ui addr: {e}"))?;
        let url = format!("http://{addr}/");
        let state = Arc::new(Mutex::new(initial));
        let st = state.clone();
        let cb = Arc::new(on_action);

        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let st = st.clone();
                let cb = cb.clone();
                thread::spawn(move || {
                    let _ = handle_conn(stream, st, cb);
                });
            }
        });

        Ok(SettingsServer { url, state })
    }

    pub fn update(&self, f: impl FnOnce(&mut UiSnapshot)) {
        if let Ok(mut s) = self.state.lock() {
            f(&mut s);
        }
    }
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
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
    out.push('"');
    out
}

fn snapshot_json(s: &UiSnapshot) -> String {
    let mut hist = String::from("[");
    for (i, line) in s.history.iter().rev().take(80).rev().enumerate() {
        if i > 0 {
            hist.push(',');
        }
        hist.push_str(&json_escape(line));
    }
    hist.push(']');
    let v = &s.settings.visual;
    format!(
        r#"{{"status":{},"state":{},"talk_keys":{},"talking":{},"mic_level":{:.3},"voice":{},"inputs":{},"history":{},"settings":{{"model":{},"fast_model":{},"live_model":{},"fallback_model":{},"free_tier_only":{},"mode":{},"drive_allowed":{},"voice_enabled":{},"control_enabled":{},"speak":{},"private":{},"stt":{},"input_device":{},"output_device":{},"listen_mode":{},"tts_engine":{},"tts_voice":{},"tts_speed":{},"tts_volume":{},"vad_sensitivity":{},"reduce_rumble":{},"endpoint_ms":{},"isle_theme":{},"smoke_opacity":{},"turbo_mode":{},"visual":{{"preset":{},"theme":{},"accent":{},"cursor_scale":{:.2},"cursor_speed":{:.2},"anim_intensity":{:.2},"motion_trail":{},"target_highlight":{},"opacity":{:.2},"sound_effects":{},"reduced_motion":{}}}}}}}"#,
        json_escape(&s.status),
        json_escape(&s.state),
        json_escape(&s.talk_keys),
        s.talking,
        s.mic_level,
        s.voice,
        s.inputs,
        hist,
        json_escape(&s.settings.model),
        json_escape(&s.settings.fast_model),
        json_escape(&s.settings.live_model),
        json_escape(&s.settings.fallback_model),
        s.settings.free_tier_only,
        json_escape(s.settings.mode.as_str()),
        s.settings.drive_allowed,
        s.settings.voice_enabled,
        s.settings.control_enabled,
        s.settings.speak,
        json_escape(&s.settings.private),
        json_escape(&s.settings.stt),
        json_escape(&s.settings.input_device),
        json_escape(&s.settings.output_device),
        json_escape(&s.settings.listen_mode),
        json_escape(&s.settings.tts_engine),
        json_escape(&s.settings.tts_voice),
        s.settings.tts_speed,
        s.settings.tts_volume,
        s.settings.vad_sensitivity,
        s.settings.reduce_rumble,
        s.settings.endpoint_ms,
        json_escape(&s.settings.isle_theme),
        s.settings.smoke_opacity,
        s.settings.turbo_mode,
        json_escape(v.preset.as_str()),
        json_escape(&v.theme),
        json_escape(&v.accent),
        v.cursor_scale,
        v.cursor_speed,
        v.anim_intensity,
        v.motion_trail,
        v.target_highlight,
        v.opacity,
        v.sound_effects,
        v.reduced_motion,
    )
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_form(body: &str) -> Vec<(String, String)> {
    body.split('&')
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            Some((url_decode(k), url_decode(v)))
        })
        .collect()
}

fn respond(mut stream: std::net::TcpStream, status: &str, content_type: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn handle_conn(
    mut stream: std::net::TcpStream,
    state: Arc<Mutex<UiSnapshot>>,
    cb: Arc<dyn Fn(UiAction) + Send + Sync>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(std::time::Duration::from_secs(5)))?;
    let mut buf = vec![0u8; 32 * 1024];
    let n = stream.read(&mut buf)?;
    if n == 0 {
        return Ok(());
    }
    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
    let (head, initial_body) = match req.split_once("\r\n\r\n") {
        Some((h, b)) => (h.to_string(), b.to_string()),
        None => return Ok(()),
    };
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("/");

    let local_host = stream.local_addr()?.to_string();
    if !lines
        .clone()
        .filter_map(|line| line.split_once(':'))
        .any(|(key, value)| key.eq_ignore_ascii_case("host") && value.trim() == local_host)
    {
        return respond(stream, "403 Forbidden", "text/plain", b"Invalid request host");
    }
    if method == "POST" {
        let local_origin = format!("http://{local_host}");
        if lines
            .clone()
            .filter_map(|line| line.split_once(':'))
            .any(|(key, value)| key.eq_ignore_ascii_case("origin") && value.trim() != local_origin)
        {
            return respond(stream, "403 Forbidden", "text/plain", b"Invalid request origin");
        }
    }
    let content_len: usize = lines
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())
                .flatten()
        })
        .unwrap_or(0);
    let mut body = initial_body;
    while body.len() < content_len && body.len() < 64 * 1024 {
        let mut extra = [0u8; 4096];
        let m = stream.read(&mut extra)?;
        if m == 0 {
            break;
        }
        body.push_str(&String::from_utf8_lossy(&extra[..m]));
    }

    let path = path.split('?').next().unwrap_or(path);
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            respond(stream, "200 OK", "text/html; charset=utf-8", PAGE_HTML.as_bytes())
        }
        ("GET", "/settings.html") | ("GET", "/isle") => {
            let html = ISLE_SETTINGS_HTML.replace(
                "</head>",
                r#"<style>html,body{background:#09090d!important;color:#fff;color-scheme:dark;margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;}</style><script defer src="/settings-host.js"></script></head>"#,
            );
            respond(stream, "200 OK", "text/html; charset=utf-8", html.as_bytes())
        }
        ("GET", "/dock.html") => {
            let bridge = r#"<style>html,body{background:#09090d!important;color:#fff;color-scheme:dark;margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;}</style></head>"#;
            let script = r#"<script>
(function(){
  const p = new URLSearchParams(location.search);
  const st = p.get('state') || 'flyout';
  const dock = document.querySelector('.dock');
  if (dock) dock.setAttribute('data-state', st);
  const ask = document.getElementById('askInput') || document.querySelector('input[type="text"]');
  if (ask) {
    ask.addEventListener('keydown', function(e){
      if (e.key === 'Enter' && ask.value.trim()) {
        fetch('/api/task', { method:'POST', body: new URLSearchParams({ text: ask.value.trim() }) });
        ask.value = '';
      }
    });
  }
  const stopBtn = document.querySelector('.btn-stop, #stopBtn');
  if (stopBtn) stopBtn.addEventListener('click', function(){ fetch('/api/stop', { method:'POST' }); });
  window.argusTalk = function(){ fetch('/api/talk', { method:'POST' }); };
})();
</script></body>"#;
            let html = ISLE_DOCK_HTML.replace("</head>", bridge).replace("</body>", script);
            respond(stream, "200 OK", "text/html; charset=utf-8", html.as_bytes())
        }
        ("GET", "/settings-host.js") => respond(
            stream,
            "200 OK",
            "text/javascript; charset=utf-8",
            include_bytes!("../ui/settings-host.js"),
        ),
        ("GET", "/api/integrations") => {
            let has = |name: &str| {
                #[cfg(windows)]
                if crate::win::app::read_key(name).is_some_and(|v| !v.trim().is_empty()) {
                    return true;
                }
                std::env::var(name).is_ok_and(|v| !v.trim().is_empty())
            };
            let installed = |name: &str| {
                std::env::var_os("PATH").is_some_and(|path| {
                    std::env::split_paths(&path).any(|dir| {
                        ["exe", "cmd"]
                            .iter()
                            .any(|ext| dir.join(format!("{name}.{ext}")).is_file())
                    })
                })
            };
            let info = serde_json::json!({
                "api_keys_configured": {
                    "nvidia_nim":has("NVIDIA_API_KEY"), "groq":has("GROQ_API_KEY"),
                    "openrouter":has("OPENROUTER_API_KEY"),
                    "gemini":has("GEMINI_API_KEY"), "openai":has("OPENAI_API_KEY")
                },
                "clis":{"agy":installed("agy"),"claude":installed("claude"),"codex":installed("codex")}
            });
            respond(stream, "200 OK", "application/json", info.to_string().as_bytes())
        }
        ("GET", "/argus-isle.css") => respond(stream, "200 OK", "text/css; charset=utf-8", ISLE_CSS.as_bytes()),
        ("GET", "/api/state") => {
            let json = state.lock().map(|s| snapshot_json(&s)).unwrap_or_else(|_| "{}".into());
            respond(stream, "200 OK", "application/json; charset=utf-8", json.as_bytes())
        }
        ("GET", "/api/telemetry") => {
            let json = state
                .lock()
                .map(|s| s.telemetry_json.clone())
                .unwrap_or_else(|_| "{}".into());
            respond(stream, "200 OK", "application/json; charset=utf-8", json.as_bytes())
        }
        ("POST", "/api/settings") => {
            let form = parse_form(&body);
            let mut key = String::new();
            let mut next = state.lock().map(|s| s.settings.clone()).unwrap_or_default();
            for (k, v) in form {
                if v.contains(['\r', '\n', '\0']) && k != "api_key" {
                    return respond(
                        stream,
                        "400 Bad Request",
                        "text/plain",
                        b"Settings must be single-line values",
                    );
                }
                match k.as_str() {
                    "model" if !v.trim().is_empty() => next.model = v.trim().to_string(),
                    "fast_model" if v.trim().is_empty() || crate::router::fast_model_spec(v.trim()) => {
                        next.fast_model = v.trim().to_string();
                    }
                    "live_model" if v.trim().is_empty() || crate::router::gemini_spec(v.trim(), "gemini-live") => {
                        next.live_model = v.trim().to_string();
                    }
                    "fallback_model" if v.trim().is_empty() || crate::router::fallback_model_spec(v.trim()) => {
                        next.fallback_model = v.trim().to_string();
                    }
                    "free_tier_only" => next.free_tier_only = v != "false",
                    "mode" => next.mode = Mode::parse(v.trim()).unwrap_or(next.mode),
                    "private" => next.private = v.trim().to_string(),
                    "stt" if !v.trim().is_empty() => next.stt = v.trim().to_string(),
                    "input_device" if !v.contains(['\r', '\n', '\0']) => next.input_device = v,
                    "output_device" if !v.contains(['\r', '\n', '\0']) => next.output_device = v,
                    "listen_mode" if matches!(v.as_str(), "push" | "wake" | "continuous") => next.listen_mode = v,
                    "tts_engine" if matches!(v.as_str(), "auto" | "windows") => next.tts_engine = v,
                    "tts_voice" if matches!(v.as_str(), "bm_george" | "bm_lewis") => next.tts_voice = v,
                    "tts_speed" => next.tts_speed = v.parse::<u16>().unwrap_or(100).clamp(70, 150),
                    "tts_volume" => next.tts_volume = v.parse::<u16>().unwrap_or(100).min(100),
                    "reduce_rumble" => next.reduce_rumble = v == "true",
                    "vad_sensitivity" => next.vad_sensitivity = v.parse::<u32>().unwrap_or(65).min(100),
                    "endpoint_ms" => next.endpoint_ms = v.parse::<u32>().unwrap_or(850).clamp(250, 3000),
                    "isle_theme" if matches!(v.as_str(), "black" | "glass" | "clear") => next.isle_theme = v,
                    "smoke_opacity" => next.smoke_opacity = v.parse::<u16>().unwrap_or(82).clamp(35, 96),
                    "voice_enabled" => next.voice_enabled = v == "true",
                    "speak" => next.speak = v == "true",
                    "control_enabled" => next.control_enabled = v == "true",
                    "drive_allowed" => next.drive_allowed = v == "true",
                    "turbo_mode" => next.turbo_mode = v == "true",
                    "preset" => {
                        let p = VisualPreset::parse(&v);
                        let theme = next.visual.theme.clone();
                        let accent = next.visual.accent.clone();
                        next.visual = VisualConfig::for_preset(p);
                        next.visual.theme = theme;
                        next.visual.accent = accent;
                    }
                    "apply_preset_only" if !v.is_empty() => {
                        let p = VisualPreset::parse(&v);
                        next.visual = VisualConfig::for_preset(p);
                    }
                    "theme" if matches!(v.as_str(), "dark" | "light" | "system") => next.visual.theme = v,
                    "accent" if v.starts_with('#') && v.len() == 7 => next.visual.accent = v,
                    "cursor_scale" => {
                        if let Ok(n) = v.parse::<f32>()
                            && n.is_finite()
                        {
                            next.visual.cursor_scale = n.clamp(0.6, 1.4);
                        }
                    }
                    "cursor_speed" => {
                        if let Ok(n) = v.parse::<f32>()
                            && n.is_finite()
                        {
                            next.visual.cursor_speed = n.clamp(0.6, 1.8);
                        }
                    }
                    "anim_intensity" => {
                        if let Ok(n) = v.parse::<f32>()
                            && n.is_finite()
                        {
                            next.visual.anim_intensity = n.clamp(0.0, 1.0);
                        }
                    }
                    "motion_trail" => next.visual.motion_trail = v == "true",
                    "target_highlight" => next.visual.target_highlight = v == "true",
                    "opacity" => {
                        if let Ok(n) = v.parse::<f32>()
                            && n.is_finite()
                        {
                            next.visual.opacity = n.clamp(0.55, 1.0);
                        }
                    }
                    "sound_effects" => next.visual.sound_effects = v == "true",
                    "reduced_motion" => next.visual.reduced_motion = v == "true",
                    "api_key" => key = v,
                    _ => {}
                }
            }
            if !next.drive_allowed && next.mode == Mode::Drive {
                next.mode = Mode::Background;
            }
            cb(UiAction::Save { settings: next, key });
            respond(stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        ("POST", "/api/integrations/test") => {
            let prov = parse_form(&body)
                .into_iter()
                .find(|(k, _)| k == "provider")
                .map(|(_, v)| v.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let free_only = state.lock().map(|s| s.settings.free_tier_only).unwrap_or(true);
            let spec = match prov.as_str() {
                "groq" => crate::app::DEFAULT_FAST_MODEL,
                "nvidia" | "nvidia_nim" => crate::app::DEFAULT_MODEL,
                "openrouter" => "openrouter:nvidia/nemotron-3.5-lightning:free",
                "gemini" => "gemini:gemini-2.5-flash",
                _ => "",
            };
            if spec.is_empty() {
                return respond(
                    stream,
                    "400 Bad Request",
                    "application/json",
                    br#"{"ok":false,"error":"Unsupported provider"}"#,
                );
            }
            #[cfg(windows)]
            let res = crate::win::text_qa::probe_provider(spec, free_only);
            #[cfg(not(windows))]
            let res = serde_json::json!({"ok":false,"error":"Provider probe requires Windows host"});
            respond(stream, "200 OK", "application/json", res.to_string().as_bytes())
        }
        ("POST", "/api/task") => {
            let text = parse_form(&body)
                .into_iter()
                .find(|(k, _)| k == "text")
                .map(|(_, v)| v.trim().to_string())
                .unwrap_or_default();
            if !text.is_empty() {
                cb(UiAction::Task(text));
            }
            respond(stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        ("POST", "/api/voice-test") => {
            if let Some((_, test)) = parse_form(&body).into_iter().find(|(name, _)| name == "test") {
                cb(UiAction::VoiceTest(test));
            }
            respond(stream, "200 OK", "application/json", b"{}")
        }
        ("POST", "/api/talk") => {
            cb(UiAction::ToggleTalk);
            respond(stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        ("POST", "/api/live") => {
            cb(UiAction::LiveTalk);
            respond(stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        ("POST", "/api/clear-history") => {
            cb(UiAction::ClearHistory);
            respond(stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        ("POST", "/api/stop") => {
            cb(UiAction::Stop);
            respond(stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        _ => respond(stream, "404 Not Found", "text/plain", b"not found"),
    }
}

pub fn open_window(url: &str) {
    open_sized(url, 820, 620);
}

pub fn open_sized(url: &str, width: i32, height: i32) {
    open_positioned(url, width, height, None);
}

pub fn open_positioned(url: &str, width: i32, height: i32, pos: Option<(i32, i32)>) {
    let candidates = [
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ];
    for edge in candidates {
        if std::path::Path::new(edge).is_file() {
            let mut cmd = std::process::Command::new(edge);
            cmd.arg(format!("--app={url}"))
                .arg(format!("--window-size={width},{height}"));
            if let Some((x, y)) = pos {
                cmd.arg(format!("--window-position={x},{y}"));
            }
            let _ = cmd.spawn();
            return;
        }
    }
    let _ = std::process::Command::new("cmd").args(["/c", "start", "", url]).spawn();
}

const ISLE_CSS: &str = include_str!("../ui/argus-isle.css");
const ISLE_DOCK_HTML: &str = include_str!("../ui/dock.html");
const ISLE_SETTINGS_HTML: &str = include_str!("../ui/settings.html");

const PAGE_HTML: &str = r##"<!doctype html>
<html lang="en" data-theme="dark">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>ARGUS</title>
<style>
  :root {
    --bg: #0a0c11;
    --sidebar: rgba(15,18,26,0.92);
    --card: rgba(22,26,37,0.88);
    --card-hover: rgba(29,34,48,0.94);
    --input: rgba(11,13,19,0.9);
    --border: rgba(255,255,255,0.085);
    --text: #f4f6fb;
    --muted: #98a2b3;
    --subtle: #667085;
    --accent: #4f8ef7;
    --accent-soft: color-mix(in srgb, var(--accent) 16%, transparent);
    --green: #22c55e;
    --green-soft: rgba(34,197,94,0.16);
    --red: #ef4444;
    --radius: 14px;
    --shadow: 0 12px 32px rgba(0,0,0,0.32);
  }
  [data-theme="light"] {
    --bg: #f4f6fa;
    --sidebar: rgba(255,255,255,0.86);
    --card: rgba(255,255,255,0.92);
    --card-hover: #f8fafc;
    --input: #f1f5f9;
    --border: rgba(15,23,42,0.09);
    --text: #0f172a;
    --muted: #475569;
    --subtle: #64748b;
    --shadow: 0 10px 28px rgba(15,23,42,0.08);
  }
  * { box-sizing: border-box; margin: 0; padding: 0; }
  html, body { height: 100%; background: var(--bg); color: var(--text); font-family: "Segoe UI Variable", "Segoe UI", system-ui, -apple-system, sans-serif; font-size: 14.5px; -webkit-font-smoothing: antialiased; overflow: hidden; }
  .shell { display: grid; grid-template-columns: 244px 1fr; height: 100vh; }

  .sidebar { background: var(--sidebar); backdrop-filter: blur(22px); border-right: 1px solid var(--border); padding: 20px 14px; display: flex; flex-direction: column; gap: 5px; }
  .brand { display: flex; align-items: center; gap: 11px; padding: 4px 10px 18px; }
  .logo { width: 32px; height: 32px; border-radius: 10px; background: var(--accent); display: grid; place-items: center; box-shadow: 0 6px 18px color-mix(in srgb, var(--accent) 38%, transparent); }
  .logo svg { width: 17px; height: 17px; fill: #fff; }
  .brand-name { font-size: 17px; font-weight: 650; letter-spacing: -0.02em; }
  .brand-sub { font-size: 11.5px; color: var(--muted); }

  .nav-btn { display: flex; align-items: center; gap: 10px; width: 100%; padding: 9px 12px; border-radius: 10px; border: 1px solid transparent; background: transparent; color: var(--muted); font-size: 14px; font-weight: 500; cursor: pointer; transition: all 140ms ease; text-align: left; }
  .nav-btn:hover { background: var(--accent-soft); color: var(--text); }
  .nav-btn.active { background: var(--card); border-color: var(--border); color: var(--text); box-shadow: 0 2px 8px rgba(0,0,0,0.08); }
  .nav-btn svg { width: 16px; height: 16px; stroke: currentColor; fill: none; stroke-width: 1.9; stroke-linecap: round; stroke-linejoin: round; }

  .sidebar-footer { margin-top: auto; padding: 13px; background: var(--card); border: 1px solid var(--border); border-radius: 12px; display: flex; flex-direction: column; gap: 9px; box-shadow: var(--shadow); }
  .status-pill { display: flex; align-items: center; gap: 8px; font-size: 12.5px; font-weight: 600; }
  .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--green); box-shadow: 0 0 10px var(--green); flex-shrink: 0; }
  .dot.talking { animation: pulse 0.9s infinite; }
  @keyframes pulse { 0%,100% { transform: scale(1); } 50% { transform: scale(1.45); opacity: 0.65; } }
  .meter { display: flex; align-items: center; gap: 3px; height: 14px; }
  .meter span { flex: 1; height: 3px; background: var(--accent); border-radius: 99px; opacity: 0.45; transition: height 80ms ease, opacity 80ms ease; }
  .hotkey-hint { font-size: 12px; color: var(--muted); display: flex; align-items: center; justify-content: space-between; }
  kbd { background: var(--input); border: 1px solid var(--border); border-bottom-width: 2px; border-radius: 6px; padding: 2px 7px; font-family: inherit; font-size: 11px; color: var(--text); }

  .main { overflow-y: auto; padding: 26px 34px 36px; display: flex; flex-direction: column; gap: 18px; }
  .top-row { display: flex; align-items: flex-start; justify-content: space-between; gap: 16px; }
  h1 { font-size: 24px; font-weight: 650; letter-spacing: -0.025em; }
  .subtitle { font-size: 13.5px; color: var(--muted); margin-top: 3px; }
  .quick-actions { display: flex; gap: 8px; flex-shrink: 0; }

  .btn { display: inline-flex; align-items: center; justify-content: center; gap: 7px; padding: 9px 15px; border-radius: 10px; border: 1px solid var(--border); background: var(--card); color: var(--text); font-size: 13.5px; font-weight: 550; cursor: pointer; transition: all 140ms ease; }
  .btn:hover { background: var(--card-hover); }
  .btn-primary { background: var(--accent); border-color: transparent; color: #fff; }
  .btn-primary:hover { filter: brightness(1.08); }
  .btn-talk { background: var(--green-soft); border-color: rgba(34,197,94,0.35); color: #22c55e; }
  .btn-talk.active { background: var(--green); color: #052e16; }
  .btn-stop { background: rgba(239,68,68,0.14); border-color: rgba(239,68,68,0.32); color: #ef4444; }

  .section { display: none; flex-direction: column; gap: 14px; }
  .section.active { display: flex; }

  .card { background: var(--card); backdrop-filter: blur(18px); border: 1px solid var(--border); border-radius: var(--radius); overflow: hidden; box-shadow: var(--shadow); }
  .card-title { font-size: 11px; font-weight: 700; letter-spacing: 0.06em; text-transform: uppercase; color: var(--subtle); padding: 14px 18px 8px; }
  .row { display: flex; align-items: center; justify-content: space-between; gap: 18px; padding: 13px 18px; border-top: 1px solid var(--border); }
  .row:first-of-type { border-top: none; }
  .row-info { display: flex; flex-direction: column; gap: 2px; }
  .row-label { font-size: 14.5px; font-weight: 550; }
  .row-desc { font-size: 12.5px; color: var(--muted); }

  .switch { position: relative; width: 42px; height: 24px; flex-shrink: 0; }
  .switch input { opacity: 0; width: 0; height: 0; }
  .slider { position: absolute; inset: 0; background: #334155; border-radius: 999px; cursor: pointer; transition: 160ms ease; }
  .slider::before { content: ""; position: absolute; width: 18px; height: 18px; left: 3px; top: 3px; background: #fff; border-radius: 50%; transition: 160ms ease; }
  .switch input:checked + .slider { background: var(--accent); }
  .switch input:checked + .slider::before { transform: translateX(18px); }

  input[type=text], input[type=password], select {
    background: var(--input); color: var(--text); border: 1px solid var(--border); border-radius: 10px;
    padding: 8px 12px; font-family: inherit; font-size: 13.5px; outline: none; min-width: 220px;
  }
  input[type=range] { width: 170px; accent-color: var(--accent); }
  input[type=color] { width: 44px; height: 32px; border: 1px solid var(--border); border-radius: 8px; background: var(--input); cursor: pointer; padding: 2px; }

  .grid-2 { display: grid; grid-template-columns: repeat(2, 1fr); gap: 10px; padding: 12px 18px 16px; }
  .grid-3 { display: grid; grid-template-columns: repeat(3, 1fr); gap: 10px; padding: 12px 18px 16px; }
  .choice { padding: 12px 14px; border-radius: 11px; border: 1px solid var(--border); background: var(--input); cursor: pointer; transition: all 140ms ease; }
  .choice:hover { border-color: var(--accent); }
  .choice.selected { border-color: var(--accent); background: var(--accent-soft); }
  .choice strong { display: block; font-size: 13.5px; margin-bottom: 2px; }
  .choice span { font-size: 12px; color: var(--muted); }

  .metrics-bar { display: grid; grid-template-columns: repeat(4, 1fr); gap: 10px; }
  .metric { background: var(--card); border: 1px solid var(--border); border-radius: 12px; padding: 12px 14px; }
  .metric .k { font-size: 11px; text-transform: uppercase; letter-spacing: 0.05em; color: var(--subtle); }
  .metric .v { font-size: 20px; font-weight: 650; margin-top: 2px; }

  .cmd-bar { display: flex; gap: 10px; }
  .cmd-bar input { flex: 1; }
  .history-box { background: var(--input); border: 1px solid var(--border); border-radius: var(--radius); padding: 12px 14px; min-height: 220px; max-height: 310px; overflow-y: auto; display: flex; flex-direction: column; gap: 7px; font-size: 13px; }
  .log-line { padding: 7px 10px; border-radius: 8px; background: var(--card); line-height: 1.4; }
  .log-line.user { background: var(--accent-soft); color: var(--text); }
  .log-line.err { background: rgba(239,68,68,0.14); color: #f87171; }
  .empty { color: var(--subtle); font-style: italic; padding: 16px; text-align: center; }

  .save-bar { display: flex; align-items: center; justify-content: space-between; margin-top: 2px; }
  .toast { font-size: 13px; color: var(--green); opacity: 0; transition: opacity 200ms ease; }
  .toast.show { opacity: 1; }
</style>
</head>
<body>
<div class="shell">
  <aside class="sidebar">
    <div class="brand">
      <div class="logo"><svg viewBox="0 0 24 24"><path d="M5 3l14 9-6.5 1.8L9.8 20.5 5 3z"/></svg></div>
      <div>
        <div class="brand-name">ARGUS</div>
        <div class="brand-sub">Desktop AI Companion</div>
      </div>
    </div>

    <button class="nav-btn active" data-tab="permissions"><svg viewBox="0 0 24 24"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg>Permissions</button>
    <button class="nav-btn" data-tab="appearance"><svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.41-1.41M17.66 6.34l1.41-1.41"/></svg>Appearance &amp; Motion</button>
    <button class="nav-btn" data-tab="mode"><svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 3"/></svg>Mode &amp; Scope</button>
    <button class="nav-btn" data-tab="brain"><svg viewBox="0 0 24 24"><rect x="4" y="4" width="16" height="16" rx="4"/><path d="M9 9h6v6H9z"/></svg>AI Brain</button>
    <button class="nav-btn" data-tab="voice">Voice Diagnostics</button>
    <button class="nav-btn" data-tab="activity"><svg viewBox="0 0 24 24"><path d="M4 17l6-6-6-6M12 19h8"/></svg>Activity &amp; Telemetry</button>

    <div class="sidebar-footer">
      <div class="status-pill"><span class="dot" id="dot"></span><span id="statusText">Ready</span></div>
      <div class="meter" id="meter"><span></span><span></span><span></span><span></span><span></span><span></span></div>
      <div class="hotkey-hint"><span>Voice Arrow</span><kbd id="hotkey">Ctrl+Space</kbd></div>
    </div>
  </aside>

  <main class="main">
    <div class="top-row">
      <div>
        <h1 id="pageTitle">Permissions</h1>
        <div class="subtitle" id="pageSub">Voice and screen control permissions, all in one place.</div>
      </div>
      <div class="quick-actions">
        <button class="btn btn-talk" id="talkBtn">Start Listening</button>
        <button class="btn btn-stop" id="stopBtn">Stop</button>
      </div>
    </div>

    <section class="section active" id="tab-permissions">
      <div class="card">
        <div class="card-title">Voice Permissions &amp; Speech Engine</div>
        <div class="row">
          <div class="row-info">
            <div class="row-label">Microphone &amp; Push-to-Talk</div>
            <div class="row-desc">Press <span id="hotkeyDesc">Ctrl+Space</span> to wake the audio-reactive arrow. Auto-stops after silence.</div>
          </div>
          <label class="switch"><input type="checkbox" id="voice_enabled"><span class="slider"></span></label>
        </div>
        <div class="row">
          <div class="row-info">
            <div class="row-label">Speak Replies Locally</div>
            <div class="row-desc">Read ARGUS replies aloud with the selected offline speech engine.</div>
          </div>
          <label class="switch"><input type="checkbox" id="speak"><span class="slider"></span></label>
        </div>
        <div class="row">
          <div class="row-info">
            <div class="row-label">Speech Recognition Engine</div>
            <div class="row-desc">Parakeet v3 needs optional <code>local-stt</code>; Windows SAPI works offline as fallback.</div>
          </div>
          <select id="stt">
            <option value="windows-speech:auto">Automatic (offline)</option>
            <option value="sherpa:zipformer">Zipformer (streaming English)</option>
            <option value="sherpa:nemotron">Nemotron (streaming multilingual)</option>
            <option value="whisper:small">Whisper Small (buffered multilingual)</option>
            <option value="windows-speech:en-US">Windows Dictation (en-US)</option>
            <option value="windows-speech:en-IN">Windows Dictation (en-IN if installed)</option>
            <option value="parakeet:v3">Prefer Parakeet v3 (requires model and runtime)</option>
          </select>
        </div>
      </div>

      <div class="card">
        <div class="card-title">Control Permissions</div>
        <div class="row">
          <div class="row-info">
            <div class="row-label">Screen &amp; App Control</div>
            <div class="row-desc">Allow ARGUS to observe windows and act on your commands.</div>
          </div>
          <label class="switch"><input type="checkbox" id="control_enabled"><span class="slider"></span></label>
        </div>
        <div class="row">
          <div class="row-info">
            <div class="row-label">Allow Drive Mode (Mouse &amp; Keyboard)</div>
            <div class="row-desc">Real mouse &amp; keyboard input. Esc twice stops everything instantly.</div>
          </div>
          <label class="switch"><input type="checkbox" id="drive_allowed"><span class="slider"></span></label>
        </div>
      </div>
    </section>

    <section class="section" id="tab-appearance">
      <div class="card">
        <div class="card-title">Visual Preset</div>
        <div class="grid-3" id="presetGrid">
          <div class="choice" data-preset="minimal"><strong>Minimal</strong><span>Compact, subtle, fastest</span></div>
          <div class="choice selected" data-preset="balanced"><strong>Balanced</strong><span>Natural motion &amp; highlights</span></div>
          <div class="choice" data-preset="immersive"><strong>Immersive</strong><span>Expressive trails &amp; sound</span></div>
        </div>
      </div>
      <div class="card">
        <div class="card-title">Theme &amp; Cursor</div>
        <div class="row"><div class="row-info"><div class="row-label">Theme</div><div class="row-desc">Sync with Windows or pick light/dark.</div></div>
          <select id="theme"><option value="dark">Dark</option><option value="light">Light</option><option value="system">System</option></select>
        </div>
        <div class="row"><div class="row-info"><div class="row-label">Accent Colour</div></div><input type="color" id="accent" value="#4f8ef7"></div>
        <div class="row"><div class="row-info"><div class="row-label">Cursor Size (<span id="scaleVal">1.00</span>×)</div></div><input type="range" id="cursor_scale" min="0.6" max="1.4" step="0.05" value="1.0"></div>
        <div class="row"><div class="row-info"><div class="row-label">Cursor Speed (<span id="speedVal">1.00</span>×)</div></div><input type="range" id="cursor_speed" min="0.6" max="1.8" step="0.05" value="1.0"></div>
        <div class="row"><div class="row-info"><div class="row-label">Animation Intensity (<span id="intVal">0.75</span>)</div></div><input type="range" id="anim_intensity" min="0" max="1" step="0.05" value="0.75"></div>
        <div class="row"><div class="row-info"><div class="row-label">Interface Opacity (<span id="opVal">0.94</span>)</div></div><input type="range" id="opacity" min="0.55" max="1" step="0.01" value="0.94"></div>
        <div class="row"><div class="row-info"><div class="row-label">Motion Trail</div></div><label class="switch"><input type="checkbox" id="motion_trail"><span class="slider"></span></label></div>
        <div class="row"><div class="row-info"><div class="row-label">Target Highlighting</div></div><label class="switch"><input type="checkbox" id="target_highlight"><span class="slider"></span></label></div>
        <div class="row"><div class="row-info"><div class="row-label">Sound Effects</div></div><label class="switch"><input type="checkbox" id="sound_effects"><span class="slider"></span></label></div>
        <div class="row"><div class="row-info"><div class="row-label">Reduced Motion</div><div class="row-desc">Accessibility mode — skips long gliding curves.</div></div><label class="switch"><input type="checkbox" id="reduced_motion"><span class="slider"></span></label></div>
      </div>
    </section>

    <section class="section" id="tab-mode">
      <div class="card">
        <div class="card-title">Control Mode</div>
        <div class="grid-2" id="modeGrid">
          <div class="choice" data-mode="background"><strong>Background</strong><span>Acts without moving your cursor</span></div>
          <div class="choice" data-mode="guide"><strong>Guide</strong><span>Highlights &amp; explains only</span></div>
          <div class="choice" data-mode="dry-run"><strong>Dry-run</strong><span>Plans steps without clicking</span></div>
          <div class="choice" data-mode="drive"><strong>Drive</strong><span>Uses real mouse &amp; keyboard</span></div>
        </div>
      </div>
      <div class="card">
        <div class="card-title">Capture Scope</div>
        <div class="row">
          <div class="row-info"><div class="row-label">Private App (Optional)</div><div class="row-desc">Leave empty so ARGUS can control everything (e.g. "open chrome" or "chrome kholo").</div></div>
          <input type="text" id="private" placeholder="e.g. notepad">
        </div>
      </div>
    </section>

    <section class="section" id="tab-brain">
      <div class="card">
        <div class="card-title">AI Brain</div>
        <div class="row">
          <div class="row-info"><div class="row-label">Primary provider</div><div class="row-desc">Handles complex requests and requests without a fast route.</div></div>
          <input type="text" id="model" placeholder="agy:default">
        </div>
        <div class="row">
          <div class="row-info"><div class="row-label">Fast Gemini model</div><div class="row-desc">Optional. Handles short questions and single-app writing requests.</div></div>
          <input type="text" id="fast_model" placeholder="gemini:&lt;model&gt;">
        </div>
        <div class="row">
          <div class="row-info"><div class="row-label">Gemini Live model</div><div class="row-desc">Optional. Streams microphone audio after you choose Talk with Gemini Live and accept the disclosure.</div></div>
          <input type="text" id="live_model" placeholder="gemini-live:&lt;model&gt;">
          <button class="btn" id="liveTalkBtn" disabled>Talk with Gemini Live</button>
        </div>
        <div class="row">
          <div class="row-info"><div class="row-label">API Key (Optional)</div><div class="row-desc">Only required for OpenAI, Anthropic, Gemini, or OpenRouter.</div></div>
          <input type="password" id="api_key" placeholder="Not needed for agy">
        </div>
      </div>
    </section>

    <section class="section" id="tab-voice">
      <div class="card">
        <div class="card-title">Voice Tests</div>
        <div class="row-desc">For the microphone and speech recognition tests, speak, then press Finish Recording. The voice activity and full pipeline tests stop after silence. Use the Stop button to cancel.</div>
        <div class="quick-actions" style="flex-wrap:wrap;margin-top:12px">
          <button class="btn" data-test="mic">Test microphone</button>
          <button class="btn" data-test="vad">Test voice activity</button>
          <button class="btn" data-test="probe">Check speech engine</button>
          <button class="btn" data-test="recognition">Test speech recognition</button>
          <button class="btn" data-test="tts">Test text-to-speech</button>
          <button class="btn" data-test="ai">Test AI provider</button>
          <button class="btn" data-test="pipeline">Test full pipeline</button>
          <button class="btn" data-test="manual">Manual endpoint</button>
        </div>
      </div>
      <div class="card">
        <div class="card-title">Capture Settings</div>
        <div class="row"><div class="row-info"><label class="row-label" for="listen_mode">Listening mode</label><div class="row-desc">In wake mode, say “Argus wake up,” wait for the prompt, then give your command. Use the voice shortcut shown in the sidebar to interrupt playback.</div></div><select id="listen_mode"><option value="push">Push to talk</option><option value="wake">Argus wake up</option><option value="continuous">Continuous conversation</option></select></div>
        <div class="row"><div class="row-info"><label class="row-label" for="reduce_rumble">Reduce microphone rumble</label><div class="row-desc">Filters low-frequency noise from vibration and airflow.</div></div><label class="switch"><input type="checkbox" id="reduce_rumble"><span class="slider"></span></label></div>
        <div class="row"><div class="row-info"><label class="row-label" for="vad_sensitivity">Voice sensitivity</label><div class="row-desc">Raise this for quiet speech and lower it when room noise triggers capture.</div></div><input id="vad_sensitivity" type="number" min="0" max="100" value="65"></div>
        <div class="row"><div class="row-info"><label class="row-label" for="endpoint_ms">End-of-speech silence (ms)</label><div class="row-desc">Increase this if natural pauses end the recording too early.</div></div><input id="endpoint_ms" type="number" min="250" max="3000" step="50" value="550"></div>
        <div class="row"><div class="row-info"><label class="row-label" for="input_device">Microphone</label><div class="row-desc" id="inputStatus">Choose a Windows recording device.</div></div>
          <select id="input_device"><option value="">Windows default</option></select>
          <button class="btn" data-test="devices">Refresh devices</button></div>
      </div>
      <div class="card">
        <div class="card-title">Speech Output</div>
        <div class="row"><label class="row-label" for="tts_engine">Engine</label><select id="tts_engine"><option value="auto">Kokoro (Windows fallback)</option><option value="windows">Windows voice</option></select></div>
        <div class="row"><label class="row-label" for="tts_voice">Kokoro voice</label><select id="tts_voice"><option value="bm_george">George · British English</option><option value="bm_lewis">Lewis · British English</option></select></div>
        <div class="row"><label class="row-label" for="output_device">Kokoro speaker</label><select id="output_device"><option value="">Windows default</option></select></div>
        <div class="row"><label class="row-label" for="tts_speed">Speed (%)</label><input id="tts_speed" type="number" min="70" max="150" value="100"></div>
        <div class="row"><label class="row-label" for="tts_volume">Volume (%)</label><input id="tts_volume" type="number" min="0" max="100" value="100"></div>
      </div>
      <div class="card">
        <div class="card-title">Pipeline</div>
        <dl id="voiceFields"></dl>
      </div>
    </section>

    <section class="section" id="tab-activity">
      <div class="metrics-bar">
        <div class="metric"><div class="k">Median</div><div class="v" id="mMedian">—</div></div>
        <div class="metric"><div class="k">P95</div><div class="v" id="mP95">—</div></div>
        <div class="metric"><div class="k">Last Anim</div><div class="v" id="mAnim">—</div></div>
        <div class="metric"><div class="k">Error (px)</div><div class="v" id="mErr">—</div></div>
      </div>
      <div class="cmd-bar">
        <input type="text" id="taskInput" placeholder="Try: open chrome, chrome kholo, minimize window, search rust…">
        <button class="btn btn-primary" id="runTaskBtn">Run</button>
      </div>
      <div class="history-box" id="historyBox"><div class="empty">No activity yet.</div></div>
    </section>

    <div class="save-bar">
      <span class="toast" id="toast">Saved and applied live</span>
      <button class="btn btn-primary" id="saveBtn">Save Changes</button>
    </div>
  </main>
</div>

<script>
  const meta = {
    permissions: ['Permissions', 'Voice and screen control permissions, all in one place.'],
    appearance: ['Appearance & Motion', 'Customize presets, frosted themes, cursor feel, and accessibility.'],
    mode: ['Mode & Scope', 'Choose how ARGUS interacts with your Windows desktop.'],
    brain: ['AI Brain', 'Persistent warm agy CLI session with automatic prompt caching.'],
    voice: ['Voice Diagnostics', 'Check real microphone capture, speech recognition, and execution.'],
    activity: ['Activity & Telemetry', 'Run commands and inspect real latency & cursor convergence.'],
  };
  let selectedMode = 'background';
  let selectedPreset = 'balanced';
  let loaded = false;

  function applyTheme(t, accent) {
    const resolved = t === 'system' ? (window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark') : t;
    document.documentElement.setAttribute('data-theme', resolved);
    if (accent) document.documentElement.style.setProperty('--accent', accent);
  }

  document.querySelectorAll('.nav-btn').forEach(btn => {
    btn.onclick = () => {
      document.querySelectorAll('.nav-btn').forEach(b => b.classList.remove('active'));
      document.querySelectorAll('.section').forEach(s => s.classList.remove('active'));
      btn.classList.add('active');
      const tab = btn.dataset.tab;
      document.getElementById('tab-' + tab).classList.add('active');
      document.getElementById('pageTitle').textContent = meta[tab][0];
      document.getElementById('pageSub').textContent = meta[tab][1];
    };
  });

  document.querySelectorAll('#modeGrid .choice').forEach(card => {
    card.onclick = () => {
      selectedMode = card.dataset.mode;
      if (selectedMode === 'drive') document.getElementById('drive_allowed').checked = true;
      renderChoices();
      saveSettings(false);
    };
  });

  document.querySelectorAll('#presetGrid .choice').forEach(card => {
    card.onclick = async () => {
      selectedPreset = card.dataset.preset;
      await fetch('/api/settings', { method: 'POST', body: new URLSearchParams({ apply_preset_only: selectedPreset }) });
      loaded = false;
      showToast('Applied ' + selectedPreset + ' preset');
      poll();
    };
  });

  function renderChoices() {
    document.querySelectorAll('#modeGrid .choice').forEach(c => c.classList.toggle('selected', c.dataset.mode === selectedMode));
    document.querySelectorAll('#presetGrid .choice').forEach(c => c.classList.toggle('selected', c.dataset.preset === selectedPreset));
  }

  function showToast(msg) {
    const t = document.getElementById('toast');
    t.textContent = msg;
    t.classList.add('show');
    setTimeout(() => t.classList.remove('show'), 2200);
  }

  async function saveSettings(toast = true) {
    applyTheme(document.getElementById('theme').value, document.getElementById('accent').value);
    const body = new URLSearchParams({
      voice_enabled: document.getElementById('voice_enabled').checked,
      speak: document.getElementById('speak').checked,
      control_enabled: document.getElementById('control_enabled').checked,
      drive_allowed: document.getElementById('drive_allowed').checked,
      stt: document.getElementById('stt').value,
      input_device: document.getElementById('input_device').value,
      vad_sensitivity: document.getElementById('vad_sensitivity').value,
      reduce_rumble: document.getElementById('reduce_rumble').checked,
      endpoint_ms: document.getElementById('endpoint_ms').value,
      listen_mode: document.getElementById('listen_mode').value,
      output_device: document.getElementById('output_device').value,
      tts_engine: document.getElementById('tts_engine').value,
      tts_voice: document.getElementById('tts_voice').value,
      tts_speed: document.getElementById('tts_speed').value,
      tts_volume: document.getElementById('tts_volume').value,
      mode: selectedMode,
      private: document.getElementById('private').value,
      model: document.getElementById('model').value || 'agy:default',
      fast_model: document.getElementById('fast_model').value,
      live_model: document.getElementById('live_model').value,
      api_key: document.getElementById('api_key').value,
      preset: selectedPreset,
      theme: document.getElementById('theme').value,
      accent: document.getElementById('accent').value,
      cursor_scale: document.getElementById('cursor_scale').value,
      cursor_speed: document.getElementById('cursor_speed').value,
      anim_intensity: document.getElementById('anim_intensity').value,
      opacity: document.getElementById('opacity').value,
      motion_trail: document.getElementById('motion_trail').checked,
      target_highlight: document.getElementById('target_highlight').checked,
      sound_effects: document.getElementById('sound_effects').checked,
      reduced_motion: document.getElementById('reduced_motion').checked,
    });
    await fetch('/api/settings', { method: 'POST', body });
    document.getElementById('api_key').value = '';
    if (toast) showToast('Saved and applied live');
  }

  ['cursor_scale','cursor_speed','anim_intensity','opacity'].forEach(id => {
    document.getElementById(id).oninput = e => {
      document.getElementById({cursor_scale:'scaleVal',cursor_speed:'speedVal',anim_intensity:'intVal',opacity:'opVal'}[id]).textContent = Number(e.target.value).toFixed(2);
    };
  });

  document.getElementById('saveBtn').onclick = () => saveSettings(true);
  ['voice_enabled','speak','control_enabled','drive_allowed','stt','input_device','vad_sensitivity','reduce_rumble','endpoint_ms','listen_mode','output_device','tts_engine','tts_voice','tts_speed','tts_volume','theme','accent','motion_trail','target_highlight','sound_effects','reduced_motion'].forEach(id => {
    document.getElementById(id).onchange = () => saveSettings(true);
  });

  document.getElementById('talkBtn').onclick = async () => {
    try { await fetch('/api/talk', { method: 'POST' }); setTimeout(poll, 100); }
    catch { showToast('ARGUS engine is not running'); }
  };
  document.getElementById('stopBtn').onclick = async () => {
    try { await fetch('/api/stop', { method: 'POST' }); setTimeout(poll, 100); } catch {}
  };

  document.getElementById('liveTalkBtn').onclick = async () => {
    try { await fetch('/api/live', { method: 'POST' }); setTimeout(poll, 100); }
    catch { showToast('ARGUS engine is not running'); }
  };

  document.querySelectorAll('[data-test]').forEach(button => {
    button.onclick = async () => {
      await fetch('/api/voice-test', {method: 'POST', body: new URLSearchParams({test: button.dataset.test})});
      await poll();
    };
  });

  let inputList = '';
  function renderVoice(d, tel) {
    const inputKey = JSON.stringify([d.inputs, d.settings?.input_device, d.settings?.output_device]);
    if (inputKey !== inputList) {
      inputList = inputKey;
      for (const [id, devices] of [['input_device', d.inputs?.devices], ['output_device', d.inputs?.outputs]]) {
        const select = document.getElementById(id);
        const selected = d.settings?.[id] || '';
        const options = [new Option('Windows default', '')];
        for (const device of devices || []) options.push(new Option(device.name, device.id));
        if (selected && !options.some(option => option.value === selected)) {
          options.push(new Option('Saved device (unavailable)', selected));
        }
        select.replaceChildren(...options);
        select.value = selected;
      }
      document.getElementById('inputStatus').textContent = d.inputs?.error || 'Choose a Windows recording device.';
    }
    const v = d.voice || {};
    const yesNo = value => value === undefined ? '—' : value ? 'Yes' : 'No';
    const level = value => value === undefined ? '—' : Number(value).toFixed(4);
    const entries = [
      ['Microphone', v.device],
      ['Capture active', yesNo(v.microphone_active)],
      ['Delivered format', v.rate ? v.rate + ' Hz mono ' + v.format : null],
      ['Audio frames', v.frames],
      ['RMS / peak', level(v.rms) + ' / ' + level(v.peak)],
      ['Clipping', yesNo(v.clipping)],
      ['Voice activity detected', yesNo(v.speech)],
      ['Recording endpoint', v.reason],
      ['Requested speech engine', v.requested_provider || d.settings?.stt],
      ['Speech engine used', v.provider],
      ['Speech engine ready', yesNo(v.provider_ready)],
      ['Wake detector ready', yesNo(v.wake_ready)],
      ['Partial transcription', v.partial],
      ['First partial', v.first_partial_ms == null ? null : v.first_partial_ms + ' ms'],
      ['Speech engine initialization', v.stt_init_ms == null ? null : v.stt_init_ms + ' ms'],
      ['Final recognition', v.final_stt_ms == null ? null : v.final_stt_ms + ' ms'],
      ['Speech output engine', v.tts_provider],
      ['Playback active', yesNo(v.playing)],
      ['Speech output initialization', v.tts_init_ms == null ? null : v.tts_init_ms + ' ms'],
      ['First audio submitted', v.first_audio_ms == null ? null : v.first_audio_ms + ' ms'],
      ['Final transcription', v.transcript],
      ['Intent', v.intent],
      ['State / request', d.state + ' / ' + tel.req_id],
      ['Last voice event', v.last_event],
      ['Active timeout', v.timeout ? v.timeout + ' (' + (v.remaining_ms / 1000).toFixed(1) + ' s left)' : null],
      ['Last error or fallback', v.last_error],
      ['Result', v.result || v.reply],
    ];
    const fields = document.getElementById('voiceFields');
    const rows = entries.map(([name, value]) => {
      const row = document.createElement('div');
      row.className = 'row';
      const term = document.createElement('dt');
      term.textContent = name;
      const description = document.createElement('dd');
      description.textContent = value ?? '—';
      row.append(term, description);
      return row;
    });
    fields.replaceChildren(...rows);
  }

  async function runTask() {
    const inp = document.getElementById('taskInput');
    const text = inp.value.trim();
    if (!text) return;
    await fetch('/api/task', { method: 'POST', body: new URLSearchParams({ text }) });
    inp.value = '';
  }
  document.getElementById('runTaskBtn').onclick = runTask;
  document.getElementById('taskInput').onkeydown = e => { if (e.key === 'Enter') runTask(); };

  async function poll() {
    try {
      const [sr, tr] = await Promise.all([fetch('/api/state'), fetch('/api/telemetry')]);
      const d = await sr.json();
      const tel = await tr.json();
      document.getElementById('statusText').textContent = d.status || 'Ready';
      document.getElementById('hotkey').textContent = d.talk_keys || 'Ctrl+Space';
      document.getElementById('hotkeyDesc').textContent = d.talk_keys || 'Ctrl+Space';
      document.getElementById('dot').classList.toggle('talking', !!d.talking);
      const tb = document.getElementById('talkBtn');
      tb.classList.toggle('active', !!d.talking);
      tb.textContent = d.talking ? 'Finish Recording' : 'Start Listening';
      renderVoice(d, tel);

      const lvl = Math.min(1, (d.mic_level || 0) * 14);
      document.querySelectorAll('#meter span').forEach((bar, i) => {
        const w = d.talking ? Math.max(3, Math.round((0.4 + 0.6 * Math.sin(Date.now()/140 + i*1.1)) * lvl * 14)) : 3;
        bar.style.height = w + 'px';
        bar.style.opacity = d.talking ? '0.95' : '0.35';
      });

      if (!loaded && d.settings) {
        const s = d.settings, v = s.visual || {};
        document.getElementById('voice_enabled').checked = !!s.voice_enabled;
        document.getElementById('speak').checked = !!s.speak;
        document.getElementById('control_enabled').checked = !!s.control_enabled;
        document.getElementById('drive_allowed').checked = !!s.drive_allowed;
        const engine = document.getElementById('stt');
        if (s.stt && !Array.from(engine.options).some(option => option.value === s.stt)) {
          engine.add(new Option(s.stt, s.stt));
        }
        engine.value = s.stt || 'windows-speech:auto';
        document.getElementById('vad_sensitivity').value = s.vad_sensitivity ?? 65;
        document.getElementById('reduce_rumble').checked = !!s.reduce_rumble;
        document.getElementById('endpoint_ms').value = s.endpoint_ms ?? 550;
        for (const id of ['listen_mode', 'tts_engine', 'tts_voice', 'tts_speed', 'tts_volume']) {
          if (s[id] != null) document.getElementById(id).value = s[id];
        }
        document.getElementById('private').value = s.private || '';
        document.getElementById('model').value = s.model || 'agy:default';
        document.getElementById('fast_model').value = s.fast_model || '';
        document.getElementById('live_model').value = s.live_model || '';
        document.getElementById('liveTalkBtn').disabled = !s.live_model || !s.voice_enabled;
        selectedMode = s.mode || 'background';
        selectedPreset = v.preset || 'balanced';
        document.getElementById('theme').value = v.theme || 'dark';
        document.getElementById('accent').value = v.accent || '#4f8ef7';
        document.getElementById('cursor_scale').value = v.cursor_scale ?? 1.0;
        document.getElementById('cursor_speed').value = v.cursor_speed ?? 1.0;
        document.getElementById('anim_intensity').value = v.anim_intensity ?? 0.75;
        document.getElementById('opacity').value = v.opacity ?? 0.94;
        document.getElementById('scaleVal').textContent = Number(v.cursor_scale ?? 1.0).toFixed(2);
        document.getElementById('speedVal').textContent = Number(v.cursor_speed ?? 1.0).toFixed(2);
        document.getElementById('intVal').textContent = Number(v.anim_intensity ?? 0.75).toFixed(2);
        document.getElementById('opVal').textContent = Number(v.opacity ?? 0.94).toFixed(2);
        document.getElementById('motion_trail').checked = !!v.motion_trail;
        document.getElementById('target_highlight').checked = !!v.target_highlight;
        document.getElementById('sound_effects').checked = !!v.sound_effects;
        document.getElementById('reduced_motion').checked = !!v.reduced_motion;
        applyTheme(v.theme || 'dark', v.accent || '#4f8ef7');
        renderChoices();
        loaded = true;
      }

      document.getElementById('mMedian').textContent = tel.median_ms ? tel.median_ms + ' ms' : '—';
      document.getElementById('mP95').textContent = tel.p95_ms ? tel.p95_ms + ' ms' : '—';
      const lastM = (tel.motion && tel.motion[0]) || null;
      document.getElementById('mAnim').textContent = lastM ? lastM.actual_ms + ' ms' : '—';
      document.getElementById('mErr').textContent = lastM ? lastM.error_px.toFixed(1) : '—';

      const hb = document.getElementById('historyBox');
      if (d.history && d.history.length) {
        hb.innerHTML = d.history.map(line => {
          const cls = line.startsWith('>') ? 'user' : (line.startsWith('Error:') ? 'err' : '');
          const esc = line.replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;');
          return `<div class="log-line ${cls}">${esc}</div>`;
        }).join('');
        hb.scrollTop = hb.scrollHeight;
      }
    } catch {}
  }
  poll();
  setInterval(poll, 350);
</script>
</body>
</html>
"##;
