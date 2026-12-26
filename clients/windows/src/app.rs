//! The Windows app (`argus-app`): a notification-area icon, a window to ask
//! in, confirmations, the companion and push to talk, around one brain
//! session. This module is the pure part (what the window shows, how the
//! brain is started, which key the brain needs), tested on any OS; the Win32
//! shell is `win/app.rs`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, atomic::AtomicBool};

use freefall_client_core::lines::{self, Line};
use freefall_client_core::plan::Mapping;
use freefall_client_core::protocol::{BrainEvent, Mode};

pub const BRAIN_URL: &str = "ws://127.0.0.1:8765/v1/session";
pub const BRAIN_PORT: u16 = 8765;
/// The default primary / heavy / vision model (NVIDIA NIM).
pub const DEFAULT_MODEL: &str = "nvidia:nvidia/nemotron-3.5-super-vl-120b-a12b";
/// The default fast model for low-latency text reasoning (Groq GPT-OSS-20B).
pub const DEFAULT_FAST_MODEL: &str = "groq:openai/gpt-oss-20b";
/// Evaluated Groq advanced text reasoning model (GPT-OSS-120B).
pub const DEFAULT_ADVANCED_TEXT_MODEL: &str = "groq:openai/gpt-oss-120b";
/// The default cross-provider fallback model (OpenRouter free tier).
pub const DEFAULT_FALLBACK_MODEL: &str = "openrouter:nvidia/nemotron-3.5-super-vl:free";
/// Provider API key environment variables in priority lookup order.
pub const PROVIDER_KEY_ENVS: &[&str] = &[
    "NVIDIA_API_KEY",
    "GROQ_API_KEY",
    "OPENROUTER_API_KEY",
    "GEMINI_API_KEY",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "DEEPSEEK_API_KEY",
];
/// Scripted demo model (no key and no network).
pub const DEMO_MODEL: &str = "fake:demo";
/// Confirmation countdown, seconds: generous enough to read and click Allow/Cancel (fails safe at 0).
pub const COUNTDOWN_S: f64 = 10.0;
/// Where saved keys live in Windows Credential Manager: `ARGUS:<ENV NAME>`.
pub const CREDENTIAL_PREFIX: &str = "ARGUS:";

/// Worker thread -> window.
#[derive(Debug)]
pub enum ToUi {
    /// The one-line state under the ask field.
    Status(String),
    /// A line for the history (a result, an error).
    Line(String),
    /// A reply from the brain: listed, and spoken when Speak replies is on.
    Say(String),
    /// Where the next command acts (global physical pixels), and what it is.
    Point(Option<[f64; 2]>, String),
    /// Ask the person; send the answer on `reply` (false when the countdown ends).
    Confirm {
        summary: String,
        seconds: f64,
        reply: Sender<bool>,
    },
    /// Ask before the session shares anything.
    Consent {
        text: String,
        reply: Sender<bool>,
    },
    Voice {
        id: u64,
        event: serde_json::Value,
    },
    Microphones(serde_json::Value),
    Request {
        id: u64,
        update: RequestUpdate,
    },
    /// Guide mode ink to draw (global physical pixels), or `Ink::Clear`.
    Ink(Ink),
}

#[derive(Debug)]
pub enum RequestUpdate {
    Stage(&'static str),
    Event(Box<ToUi>),
    Done(String),
    Failed(String),
}

/// Window -> worker thread.
#[derive(Debug)]
pub enum ToWorker {
    /// Pre-warm the bundled/source brain in the background right on startup.
    Warmup,
    Task {
        id: u64,
        text: String,
        pointer: Option<[f64; 2]>,
        cancel: Arc<AtomicBool>,
    },
    Live {
        id: u64,
        cancel: Arc<AtomicBool>,
        playback: Arc<std::sync::Mutex<()>>,
    },
    Stop,
    Mode(Mode),
    /// Saved settings changed: a new session (and brain) on the next ask.
    Reconfigure(Settings),
    /// The window that was in front when the person asked (not Freefall's):
    /// the app Background mode works in when no Private app is set.
    Target(Option<isize>),
    Quit,
}

/// Visual presets matching the Phase 2 design spec (Balanced is default).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualPreset {
    Minimal,
    Balanced,
    Immersive,
}

impl VisualPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            VisualPreset::Minimal => "minimal",
            VisualPreset::Balanced => "balanced",
            VisualPreset::Immersive => "immersive",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "minimal" => VisualPreset::Minimal,
            "immersive" => VisualPreset::Immersive,
            _ => VisualPreset::Balanced,
        }
    }
}

/// Customizable appearance & motion preferences persisted in `app.txt`.
#[derive(Debug, Clone, PartialEq)]
pub struct VisualConfig {
    pub preset: VisualPreset,
    /// "dark", "light", or "system".
    pub theme: String,
    /// Hex accent color (e.g. "#4f8ef7").
    pub accent: String,
    /// 0.6 ..= 1.4
    pub cursor_scale: f32,
    /// 0.6 ..= 1.8
    pub cursor_speed: f32,
    /// 0.0 ..= 1.0
    pub anim_intensity: f32,
    pub motion_trail: bool,
    pub target_highlight: bool,
    /// 0.55 ..= 1.0
    pub opacity: f32,
    pub sound_effects: bool,
    pub reduced_motion: bool,
}

impl Default for VisualConfig {
    fn default() -> Self {
        Self::for_preset(VisualPreset::Balanced)
    }
}

impl VisualConfig {
    pub fn for_preset(preset: VisualPreset) -> Self {
        match preset {
            VisualPreset::Minimal => VisualConfig {
                preset,
                theme: "dark".into(),
                accent: "#4f8ef7".into(),
                cursor_scale: 0.85,
                cursor_speed: 1.35,
                anim_intensity: 0.35,
                motion_trail: false,
                target_highlight: false,
                opacity: 0.96,
                sound_effects: false,
                reduced_motion: false,
            },
            VisualPreset::Balanced => VisualConfig {
                preset,
                theme: "dark".into(),
                accent: "#4f8ef7".into(),
                cursor_scale: 1.0,
                cursor_speed: 1.0,
                anim_intensity: 0.75,
                motion_trail: true,
                target_highlight: true,
                opacity: 0.94,
                sound_effects: false,
                reduced_motion: false,
            },
            VisualPreset::Immersive => VisualConfig {
                preset,
                theme: "dark".into(),
                accent: "#4f8ef7".into(),
                cursor_scale: 1.15,
                cursor_speed: 0.9,
                anim_intensity: 1.0,
                motion_trail: true,
                target_highlight: true,
                opacity: 0.92,
                sound_effects: true,
                reduced_motion: false,
            },
        }
    }

    pub fn accent_rgb(&self) -> (u8, u8, u8) {
        let hex = self.accent.trim().trim_start_matches('#');
        if hex.len() == 6
            && hex.is_ascii()
            && let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&hex[0..2], 16),
                u8::from_str_radix(&hex[2..4], 16),
                u8::from_str_radix(&hex[4..6], 16),
            )
        {
            return (r, g, b);
        }
        (0x4F, 0x8E, 0xF7)
    }
}

/// What the app remembers between runs (never a key: keys are in Credential
/// Manager). One `name=value` per line in `%APPDATA%\ARGUS\app.txt`.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub model: String,
    pub fast_model: String,
    pub live_model: String,
    pub fallback_model: String,
    pub free_tier_only: bool,
    pub mode: Mode,
    pub drive_allowed: bool,
    /// Allow microphone / push-to-talk voice input right from the main UI.
    pub voice_enabled: bool,
    /// Allow screen & app control actions right from the main UI.
    pub control_enabled: bool,
    /// Speak replies with the Windows voice, on this computer (off by default, as on macOS).
    pub speak: bool,
    /// Private mode: share and read only this app (an executable name, as
    /// `--private`); empty shares the full screen.
    pub private: String,
    /// Configurable speech-to-text backend (`windows-speech:auto` fallback or `parakeet:v3`).
    pub stt: String,
    pub input_device: String,
    pub output_device: String,
    pub listen_mode: String,
    pub tts_engine: String,
    pub tts_voice: String,
    pub tts_speed: u16,
    pub tts_volume: u16,
    pub vad_sensitivity: u32,
    pub reduce_rumble: bool,
    pub endpoint_ms: u32,
    pub isle_theme: String,
    pub smoke_opacity: u16,
    /// Fast mode for low-risk non-sensitive local & Q&A actions.
    /// Defaults to `true` for authenticated owner sessions; never bypasses
    /// credential, payment, signature, destructive, or consequential-send confirmations.
    pub turbo_mode: bool,
    /// Visual customization and animation preset.
    pub visual: VisualConfig,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            model: DEFAULT_MODEL.into(),
            fast_model: String::new(),
            live_model: String::new(),
            fallback_model: String::new(),
            free_tier_only: true,
            mode: Mode::Background,
            drive_allowed: false,
            voice_enabled: true,
            control_enabled: true,
            speak: false,
            private: String::new(),
            stt: "windows-speech:auto".into(),
            input_device: String::new(),
            output_device: String::new(),
            listen_mode: "push".into(),
            tts_engine: "auto".into(),
            tts_voice: "bm_george".into(),
            tts_speed: 100,
            tts_volume: 100,
            vad_sensitivity: 65,
            reduce_rumble: false,
            endpoint_ms: 850,
            isle_theme: "glass".into(),
            smoke_opacity: 82,
            turbo_mode: true,
            visual: VisualConfig::default(),
        }
    }
}

impl Settings {
    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        let mut settings_version: u32 = 0;
        let mut saw_turbo = false;
        for (k, v) in text
            .trim_start_matches('\u{feff}')
            .lines()
            .filter_map(|l| l.split_once('='))
        {
            let v = v.trim();
            match k.trim() {
                "settings_version" => settings_version = v.parse::<u32>().unwrap_or(0),
                "model" if !v.is_empty() => s.model = v.into(),
                "fast_model" if crate::router::fast_model_spec(v) => s.fast_model = v.into(),
                "live_model" if crate::router::gemini_spec(v, "gemini-live") => s.live_model = v.into(),
                "fallback_model" if v.is_empty() || crate::router::fallback_model_spec(v) => {
                    s.fallback_model = v.into()
                }
                "free_tier_only" => s.free_tier_only = v != "false",
                "mode" => s.mode = Mode::parse(v).unwrap_or(s.mode),
                "drive_allowed" => s.drive_allowed = v == "true",
                "voice_enabled" => s.voice_enabled = v == "true",
                "control_enabled" => s.control_enabled = v == "true",
                "private" => s.private = v.into(),
                "speak" => s.speak = v == "true",
                "stt" if !v.is_empty() => s.stt = v.into(),
                "input_device" => s.input_device = v.into(),
                "output_device" => s.output_device = v.into(),
                "listen_mode" if matches!(v, "push" | "wake" | "continuous") => s.listen_mode = v.into(),
                "tts_engine" if matches!(v, "auto" | "windows") => s.tts_engine = v.into(),
                "tts_voice" if matches!(v, "bm_george" | "bm_lewis") => s.tts_voice = v.into(),
                "tts_speed" => s.tts_speed = v.parse::<u16>().unwrap_or(100).clamp(70, 150),
                "tts_volume" => s.tts_volume = v.parse::<u16>().unwrap_or(100).min(100),
                "reduce_rumble" => s.reduce_rumble = v == "true",
                "vad_sensitivity" => s.vad_sensitivity = v.parse::<u32>().unwrap_or(65).min(100),
                "endpoint_ms" => s.endpoint_ms = v.parse::<u32>().unwrap_or(850).clamp(250, 3000),
                "isle_theme" if matches!(v, "black" | "glass" | "clear") => s.isle_theme = v.into(),
                "turbo_mode" => {
                    saw_turbo = true;
                    s.turbo_mode = v == "true";
                }
                "smoke_opacity" => s.smoke_opacity = v.parse::<u16>().unwrap_or(82).clamp(35, 96),
                "preset" => s.visual.preset = VisualPreset::parse(v),
                "theme" if matches!(v, "dark" | "light" | "system") => s.visual.theme = v.into(),
                "accent" if v.starts_with('#') && v.len() == 7 => s.visual.accent = v.into(),
                "cursor_scale" => {
                    if let Ok(n) = v.parse::<f32>() {
                        s.visual.cursor_scale = n.clamp(0.6, 1.4);
                    }
                }
                "cursor_speed" => {
                    if let Ok(n) = v.parse::<f32>() {
                        s.visual.cursor_speed = n.clamp(0.6, 1.8);
                    }
                }
                "anim_intensity" => {
                    if let Ok(n) = v.parse::<f32>() {
                        s.visual.anim_intensity = n.clamp(0.0, 1.0);
                    }
                }
                "motion_trail" => s.visual.motion_trail = v == "true",
                "target_highlight" => s.visual.target_highlight = v == "true",
                "opacity" => {
                    if let Ok(n) = v.parse::<f32>() {
                        s.visual.opacity = n.clamp(0.55, 1.0);
                    }
                }
                "sound_effects" => s.visual.sound_effects = v == "true",
                "reduced_motion" => s.visual.reduced_motion = v == "true",
                _ => {}
            }
        }
        // Migrate pre-v2 settings files that persisted the old default `turbo_mode=false`.
        // Starting at v2, an explicit `turbo_mode=false` is respected as user opt-out.
        if settings_version < 2 && saw_turbo && !s.turbo_mode {
            s.turbo_mode = true;
        }
        if s.mode == Mode::Drive && !s.drive_allowed {
            s.mode = Mode::Background;
        }
        s
    }

    pub fn format(&self) -> String {
        format!(
            "settings_version=2\nmodel={}\nfast_model={}\nlive_model={}\nfallback_model={}\nfree_tier_only={}\nmode={}\ndrive_allowed={}\nvoice_enabled={}\ncontrol_enabled={}\nspeak={}\nprivate={}\nstt={}\ninput_device={}\noutput_device={}\nlisten_mode={}\ntts_engine={}\ntts_voice={}\ntts_speed={}\ntts_volume={}\nvad_sensitivity={}\nreduce_rumble={}\nendpoint_ms={}\nisle_theme={}\nsmoke_opacity={}\nturbo_mode={}\npreset={}\ntheme={}\naccent={}\ncursor_scale={:.2}\ncursor_speed={:.2}\nanim_intensity={:.2}\nmotion_trail={}\ntarget_highlight={}\nopacity={:.2}\nsound_effects={}\nreduced_motion={}\n",
            self.model,
            self.fast_model,
            self.live_model,
            self.fallback_model,
            self.free_tier_only,
            self.mode.as_str(),
            self.drive_allowed,
            self.voice_enabled,
            self.control_enabled,
            self.speak,
            self.private,
            self.stt,
            self.input_device,
            self.output_device,
            self.listen_mode,
            self.tts_engine,
            self.tts_voice,
            self.tts_speed,
            self.tts_volume,
            self.vad_sensitivity,
            self.reduce_rumble,
            self.endpoint_ms,
            self.isle_theme,
            self.smoke_opacity,
            self.turbo_mode,
            self.visual.preset.as_str(),
            self.visual.theme,
            self.visual.accent,
            self.visual.cursor_scale,
            self.visual.cursor_speed,
            self.visual.anim_intensity,
            self.visual.motion_trail,
            self.visual.target_highlight,
            self.visual.opacity,
            self.visual.sound_effects,
            self.visual.reduced_motion,
        )
    }
}

/// The app a session works in: the Private app when one is set; otherwise,
/// in Background mode, the app that was in front when the person asked (as
/// the macOS app acts in the app you are using); otherwise none.
#[derive(Debug, Clone, PartialEq)]
pub enum TargetChoice {
    None,
    Named(String),
    Front(isize),
    /// Background with nothing to work in.
    Missing,
}

pub fn choose_target(s: &Settings, front: Option<isize>) -> TargetChoice {
    let private = s.private.trim();
    if !private.is_empty() {
        return TargetChoice::Named(private.into());
    }
    match (s.mode, front) {
        (Mode::Background, Some(h)) => TargetChoice::Front(h),
        (Mode::Background, None) => TargetChoice::Missing,
        _ => TargetChoice::None,
    }
}

/// An app's name from its image path: `C:\x\Notepad.exe` is `Notepad`.
pub fn app_name(image_path: &str) -> String {
    let file = image_path.rsplit(['\\', '/']).next().unwrap_or(image_path);
    file.strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(file)
        .to_string()
}

/// The app icon, drawn in code (no resource compiler): a Freefall-blue disc
/// with a white dot, edges smoothed. `size`x`size` BGRA pixels, top row first.
pub fn icon_pixels(size: u32) -> Vec<u32> {
    let c = size as f64 / 2.0;
    let cover = |d: f64, r: f64| (r - d + 0.5).clamp(0.0, 1.0);
    let mut px = Vec::with_capacity((size * size) as usize);
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f64 + 0.5 - c).powi(2) + (y as f64 + 0.5 - c).powi(2)).sqrt();
            let disc = cover(d, c - 1.0);
            let dot = cover(d, c * 0.32);
            let (r, g, b) = (
                0x3B as f64 + (255.0 - 0x3B as f64) * dot,
                0x8A as f64 + (255.0 - 0x8A as f64) * dot,
                0xF5 as f64 + (255.0 - 0xF5 as f64) * dot,
            );
            let a = (disc * 255.0).round() as u32;
            px.push(a << 24 | (r.round() as u32) << 16 | (g.round() as u32) << 8 | b.round() as u32);
        }
    }
    px
}

/// One v1 ink line on screen, in global physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ink {
    Circle { center: [f64; 2], radius: f64 },
    Arrow { from: [f64; 2], to: [f64; 2] },
    Highlight { rect: [f64; 4] },
    Clear,
}

/// A Guide line (`circle X Y R`, `arrow X1 Y1 X2 Y2`, `highlight X Y W H`,
/// `clear`, in frame pixels) placed on screen with its frame's mapping. Only
/// lines the core accepts as ink (lines::parse) are drawn.
pub fn ink(line: &str, m: &Mapping) -> Option<Ink> {
    if !matches!(lines::parse(line), Ok(Line::Ink { .. })) {
        return None;
    }
    let mut words = line.split_whitespace();
    let verb = words.next()?;
    let n: Vec<i64> = words.map(|w| w.parse().ok()).collect::<Option<_>>()?;
    let at = |x: i64, y: i64| m.to_global(x, y).ok().map(|(x, y)| [x, y]);
    let scale = m.region[2] / m.frame[0].max(1) as f64;
    match (verb, n.as_slice()) {
        ("circle", [x, y, r]) => Some(Ink::Circle {
            center: at(*x, *y)?,
            radius: *r as f64 * scale,
        }),
        ("arrow", [x, y, u, v]) => Some(Ink::Arrow {
            from: at(*x, *y)?,
            to: at(*u, *v)?,
        }),
        ("highlight", [x, y, w, h]) => {
            let [l, t] = at(*x, *y)?;
            Some(Ink::Highlight {
                rect: [
                    l,
                    t,
                    *w as f64 * scale,
                    *h as f64 * m.region[3] / m.frame[1].max(1) as f64,
                ],
            })
        }
        ("clear", []) => Some(Ink::Clear),
        _ => None,
    }
}

/// Explain the data the app shares and name the jobs reported by the brain.
pub fn disclosure(recipients: &str) -> String {
    format!(
        "ARGUS transcribes microphone audio on this computer. When a request needs the brain, \
         it shares your transcript or typed request and the selected screen and app context.\n\n{recipients}\n\n\
         Press Esc twice to stop the current request."
    )
}

/// What the window shows for a brain event, if anything.
pub fn describe(event: &BrainEvent) -> Option<ToUi> {
    match event {
        BrainEvent::Label(l) => Some(ToUi::Status(l.label.clone())),
        BrainEvent::Say(s) => Some(ToUi::Say(s.text.clone())),
        BrainEvent::Error(e) => Some(ToUi::Line(format!("Error: {}", e.message))),
        BrainEvent::TaskUpdated(t) => match t.state.as_str() {
            "done" => Some(ToUi::Line(format!("Done: {}", t.title))),
            "stopped" => Some(ToUi::Line(format!("Stopped: {}", t.title))),
            _ => None,
        },
        _ => None,
    }
}

/// The task is over: done or stopped, or the brain went back to listening
/// (as the core treats "Paused" and "Listening"). Frames stop here.
pub fn task_ended(event: &BrainEvent) -> bool {
    match event {
        BrainEvent::TaskUpdated(t) => matches!(t.state.as_str(), "done" | "stopped"),
        BrainEvent::Label(l) => matches!(l.label.as_str(), "Paused" | "Listening"),
        _ => false,
    }
}

/// How long a confirmation waits, as the macOS app: the brain's countdown,
/// at most the person's limit; an unusable value takes the limit, then 10 s.
pub fn confirm_wait(requested: f64, limit: f64) -> f64 {
    let cap = if limit.is_finite() && limit > 0.0 { limit } else { 10.0 };
    let asked = if requested.is_finite() && requested > 0.0 {
        requested
    } else {
        cap
    };
    asked.min(cap)
}

/// The countdown pill's text.
pub fn countdown_text(summary: &str, left: f64) -> String {
    let left = left.ceil().max(0.0) as u64;
    format!("{summary} in {left} s. Choose Now to do it; otherwise ARGUS does not.")
}

/// The brain to start when nothing answers on the brain port: the installed
/// one next to this app (`bin\..\brain\python`, as `freefall-brain.cmd`), else
/// the Python in `FREEFALL_PYTHON`, else a `.venv\Scripts\python.exe` found in
/// an ancestor folder of the executable (a source checkout). Isolated (-I) so
/// nothing unexpected loads code into the brain.
pub fn brain_launch(
    exe: &Path,
    model: &str,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<(PathBuf, Vec<String>)> {
    let serve = |mut args: Vec<String>| {
        args.extend(["-m", "freefall.cli", "serve", "--provider", model].map(String::from));
        args
    };
    let installed = exe.parent()?.parent()?.join("brain").join("python").join("python.exe");
    if exists(&installed) {
        return Some((installed, serve(vec!["-I".into(), "-B".into()])));
    }
    if let Some(p) = env("FREEFALL_PYTHON").filter(|p| !p.trim().is_empty()) {
        let python = PathBuf::from(p);
        if exists(&python) {
            return Some((python, serve(vec!["-I".into(), "-B".into()])));
        }
    }
    // Source checkout auto-detection: e.g. <repo>\clients\target\release\freefall-app.exe
    // finds <repo>\.venv\Scripts\python.exe without needing env vars.
    let mut dir = exe.parent();
    while let Some(d) = dir {
        let venv_py = d.join(".venv").join("Scripts").join("python.exe");
        if exists(&venv_py) {
            return Some((venv_py, serve(vec!["-I".into(), "-B".into()])));
        }
        dir = d.parent();
    }
    None
}

/// Free-tier-only guard: never route to paid-only providers or non-`:free`
/// OpenRouter models unless `free_tier_only` is explicitly disabled.
pub fn is_free_tier_model(spec: &str) -> bool {
    let Some((vendor, model)) = spec.trim().split_once(':') else {
        return false;
    };
    match vendor {
        "fake" | "ollama" | "lmstudio" | "vllm" | "agy" | "nvidia" | "groq" | "gemini" | "gemini-live" => true,
        "openrouter" => model.ends_with(":free"),
        _ => false,
    }
}

/// The environment variable a model's key goes in, as the brain reads it
/// (`config.py`'s DEFAULT_KEY_ENVS); None for models that need no key.
pub fn key_env(model: &str) -> Option<&'static str> {
    match model.split(':').next().unwrap_or_default() {
        "openai" | "openai-realtime" => Some("OPENAI_API_KEY"),
        "anthropic" => Some("ANTHROPIC_API_KEY"),
        "gemini" | "gemini-live" | "gemini-computer-use" => Some("GEMINI_API_KEY"),
        "openrouter" => Some("OPENROUTER_API_KEY"),
        "deepseek" => Some("DEEPSEEK_API_KEY"),
        "nvidia" => Some("NVIDIA_API_KEY"),
        "groq" => Some("GROQ_API_KEY"),
        _ => None,
    }
}

/// The modes the window offers; Drive only after the person allowed it.
pub fn modes(drive_allowed: bool) -> Vec<Mode> {
    let mut m = vec![Mode::Background, Mode::DryRun, Mode::Guide];
    if drive_allowed {
        m.push(Mode::Drive);
    }
    m
}

pub fn mode_name(m: Mode) -> &'static str {
    match m {
        Mode::DryRun => "Dry-run (plans only)",
        Mode::Background => "Background (no cursor)",
        Mode::Guide => "Guide (point & explain)",
        Mode::Drive => "Drive (mouse & keys)",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freefall_client_core::protocol::{ErrorEvent, LabelUpdated, Say, TaskUpdated};

    #[test]
    fn the_window_shows_labels_replies_errors_and_task_ends() {
        let label = BrainEvent::Label(LabelUpdated {
            label: "Thinking".into(),
            detail: None,
        });
        assert!(matches!(describe(&label), Some(ToUi::Status(s)) if s == "Thinking"));
        let say = BrainEvent::Say(Say { text: "Hi".into() });
        assert!(matches!(describe(&say), Some(ToUi::Say(s)) if s == "Hi"));
        let err = BrainEvent::Error(ErrorEvent {
            code: "audio".into(),
            message: "No speech heard".into(),
            speech_fallback: None,
        });
        assert!(matches!(describe(&err), Some(ToUi::Line(s)) if s == "Error: No speech heard"));
        let task = |state: &str| {
            BrainEvent::TaskUpdated(TaskUpdated {
                task_id: serde_json::json!(1),
                state: state.into(),
                title: "Search".into(),
            })
        };
        assert!(matches!(describe(&task("done")), Some(ToUi::Line(s)) if s == "Done: Search"));
        assert!(describe(&task("running")).is_none());
        assert!(task_ended(&task("done")) && task_ended(&task("stopped")));
        assert!(!task_ended(&task("running")));
        assert!(task_ended(&BrainEvent::Label(LabelUpdated {
            label: "Listening".into(),
            detail: None
        })));
        assert!(!task_ended(&label), "Thinking is still working");
    }

    #[test]
    fn a_confirmation_waits_like_the_mac_app_and_says_what_happens_at_zero() {
        assert_eq!(confirm_wait(30.0, 3.0), 3.0);
        assert_eq!(confirm_wait(2.0, 3.0), 2.0);
        assert_eq!(confirm_wait(f64::NAN, 3.0), 3.0);
        assert_eq!(confirm_wait(0.0, 0.0), 10.0);
        let t = countdown_text("Press Search", 2.2);
        assert!(t.starts_with("Press Search in 3 s"), "{t}");
        assert!(t.contains("otherwise ARGUS does not"), "{t}");
    }

    #[test]
    fn the_installed_brain_wins_then_the_source_checkout() {
        let exe = Path::new(r"C:\Program Files\ARGUS\bin\argus-app.exe");
        let installed = Path::new(r"C:\Program Files\ARGUS\brain\python\python.exe");
        let none = |_: &str| None;
        let (py, args) = brain_launch(exe, "fake:demo", &none, &|p| p == installed).unwrap();
        assert_eq!(py, installed);
        assert_eq!(
            args,
            ["-I", "-B", "-m", "freefall.cli", "serve", "--provider", "fake:demo"],
            "isolated, as argus-brain.cmd"
        );
        let dev = |k: &str| (k == "FREEFALL_PYTHON").then(|| r"C:\src\freefall\.venv\Scripts\python.exe".to_string());
        let (py, args) = brain_launch(exe, "openai:x", &dev, &|p| !p.starts_with(r"C:\Program Files")).unwrap();
        assert_eq!(py, Path::new(r"C:\src\freefall\.venv\Scripts\python.exe"));
        assert_eq!(&args[..2], ["-I", "-B"], "explicit runtimes are isolated too");
        assert!(
            brain_launch(exe, "x", &none, &|_| false).is_none(),
            "nothing found: say so, start nothing"
        );
        assert!(
            brain_launch(exe, "x", &dev, &|_| false).is_none(),
            "a missing python is not run"
        );
    }

    #[test]
    fn keys_go_in_the_variable_the_brain_reads() {
        assert_eq!(
            key_env("openrouter:google/gemini-3.1-flash-lite"),
            Some("OPENROUTER_API_KEY")
        );
        assert_eq!(key_env("anthropic:claude-haiku-5-5"), Some("ANTHROPIC_API_KEY"));
        assert_eq!(key_env("nvidia:meta/llama-3.1-8b-instruct"), Some("NVIDIA_API_KEY"));
        assert_eq!(key_env("groq:openai/gpt-oss-20b"), Some("GROQ_API_KEY"));
        assert_eq!(key_env("fake:demo"), None);
        assert_eq!(key_env("agy:default"), None, "agy CLI needs no key");
        assert_eq!(key_env("ollama:llama4"), None, "local models need no key");
        assert!(is_free_tier_model("groq:openai/gpt-oss-20b"));
        assert!(is_free_tier_model("nvidia:nvidia/nemotron-3.5-super-vl-120b-a12b"));
        assert!(is_free_tier_model("openrouter:nvidia/nemotron-3.5-lightning:free"));
        assert!(!is_free_tier_model("openrouter:openai/gpt-4o"));
        assert!(!is_free_tier_model("openai:gpt-4o-mini"));
        assert!(!is_free_tier_model("anthropic:claude-haiku-4-5"));
    }

    #[test]
    fn settings_round_trip_and_never_start_in_drive_unless_allowed() {
        let s = Settings {
            model: "openrouter:google/gemini-3.1-flash-lite".into(),
            fast_model: "gemini:test-fast".into(),
            live_model: "gemini-live:test-live".into(),
            fallback_model: "openrouter:nvidia/nemotron-3.5-lightning:free".into(),
            free_tier_only: true,
            mode: Mode::Guide,
            drive_allowed: true,
            voice_enabled: true,
            control_enabled: false,
            speak: true,
            private: "notepad".into(),
            stt: "windows-speech:auto".into(),
            input_device: String::new(),
            output_device: String::new(),
            listen_mode: "push".into(),
            tts_engine: "auto".into(),
            tts_voice: "bm_george".into(),
            tts_speed: 100,
            tts_volume: 100,
            vad_sensitivity: 65,
            reduce_rumble: true,
            endpoint_ms: 1100,
            isle_theme: "clear".into(),
            smoke_opacity: 70,
            turbo_mode: true,
            visual: VisualConfig::for_preset(VisualPreset::Immersive),
        };
        assert_eq!(Settings::parse(&s.format()), s);
        assert_eq!(Settings::parse(""), Settings::default());
        assert_eq!(Settings::parse("\u{feff}model=fake:demo\n").model, "fake:demo");
        let sneaky = Settings::parse("mode=drive\ndrive_allowed=false\n");
        assert_eq!(sneaky.mode, Mode::Background, "Drive needs its own consent");
        // Pre-v2 persisted `turbo_mode=false` migrates to autonomous default.
        assert!(Settings::parse("turbo_mode=false\n").turbo_mode);
        // v2 explicit opt-out is preserved.
        assert!(!Settings::parse("settings_version=2\nturbo_mode=false\n").turbo_mode);
    }

    #[test]
    fn disclosure_names_the_reported_jobs_and_microphone() {
        let jobs = "OpenAI (planner); Anthropic (safety check)";
        let text = disclosure(jobs);
        assert!(text.contains(jobs));
        assert!(text.contains("microphone audio"));
        assert!(text.contains("Esc twice"));
    }

    #[test]
    fn background_works_in_the_private_app_or_the_app_in_front() {
        let mut s = Settings::default();
        assert_eq!(choose_target(&s, Some(7)), TargetChoice::Front(7));
        assert_eq!(choose_target(&s, None), TargetChoice::Missing);
        s.private = " notepad ".into();
        assert_eq!(
            choose_target(&s, Some(7)),
            TargetChoice::Named("notepad".into()),
            "Private wins"
        );
        s.private.clear();
        s.mode = Mode::DryRun;
        assert_eq!(
            choose_target(&s, Some(7)),
            TargetChoice::None,
            "full screen outside Background"
        );
        assert_eq!(app_name(r"C:\Windows\System32\notepad.exe"), "notepad");
        assert_eq!(app_name("Calc.EXE"), "Calc");
    }

    #[test]
    fn the_icon_is_a_round_opaque_disc_on_a_clear_square() {
        let px = icon_pixels(32);
        assert_eq!(px.len(), 32 * 32);
        let alpha = |x: usize, y: usize| px[y * 32 + x] >> 24;
        assert_eq!(alpha(0, 0), 0, "corners are clear");
        assert_eq!(alpha(16, 16), 255);
        assert_eq!(px[16 * 32 + 16] & 0x00FF_FFFF, 0x00FF_FFFF, "a white dot in the middle");
        assert_eq!(px[16 * 32 + 4] & 0x00FF_FFFF, 0x003B_8AF5, "Freefall blue around it");
    }

    #[test]
    fn guide_ink_lands_where_the_frame_pixels_are_on_screen() {
        // A 960x540 frame of a 1920x1080 display whose origin is (100, 0).
        let m = Mapping {
            region: [100.0, 0.0, 1920.0, 1080.0],
            frame: [960, 540],
        };
        assert_eq!(
            ink("circle 10 20 5", &m),
            Some(Ink::Circle {
                center: [121.0, 41.0],
                radius: 10.0
            })
        );
        assert_eq!(
            ink("arrow 0 0 10 0", &m),
            Some(Ink::Arrow {
                from: [101.0, 1.0],
                to: [121.0, 1.0]
            })
        );
        assert_eq!(
            ink("highlight 10 20 30 40", &m),
            Some(Ink::Highlight {
                rect: [121.0, 41.0, 60.0, 80.0]
            })
        );
        assert_eq!(ink("clear", &m), Some(Ink::Clear));
        for not_ink in [
            "click 10 20",
            "circle 10 20 0",
            "circle 5000 20 5",
            "box 1 2 3 4",
            "say \"circle 1 2 3\"",
        ] {
            assert_eq!(ink(not_ink, &m), None, "{not_ink}");
        }
    }

    #[test]
    fn drive_is_offered_only_when_allowed() {
        assert!(!modes(false).contains(&Mode::Drive));
        assert_eq!(modes(true).last(), Some(&Mode::Drive));
        assert_eq!(modes(false)[0], Mode::Background, "the app default, as on macOS");
    }
}
