//! Self-diagnostics for `--doctor`.
//!
//! Reports the status of the Python runtime, `freefall.cli` importability,
//! the `agy` CLI on `PATH`, saved settings files, API key presence (never
//! their values), and the loopback brain port.
//!
//! OS-neutral: callers can inject environment, filesystem, and probe hooks
//! for deterministic unit tests.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Default loopback address for the local brain server.
pub const DEFAULT_BRAIN_ADDR: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), 8765);

/// API key environment variables checked for presence (values are never printed).
pub const API_KEY_ENVS: &[&str] = &[
    "GEMINI_API_KEY",
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "OPENROUTER_API_KEY",
    "NVIDIA_API_KEY",
    "GROQ_API_KEY",
];

/// Outcome of a single diagnostic check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Ok => "OK",
            Status::Warn => "WARN",
            Status::Fail => "FAIL",
        }
    }
}

/// A single diagnostic check result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: &'static str,
    pub status: Status,
    pub detail: String,
}

/// Full diagnostic report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub checks: Vec<Check>,
}

impl Report {
    /// True if any check failed.
    pub fn has_failures(&self) -> bool {
        self.checks.iter().any(|c| c.status == Status::Fail)
    }

    /// Exit code for `--doctor`: 0 when no checks failed, 1 otherwise.
    pub fn exit_code(&self) -> i32 {
        if self.has_failures() { 1 } else { 0 }
    }

    /// Render a human-readable multi-line report.
    pub fn format(&self) -> String {
        let mut out = String::from("ARGUS Doctor\n");
        let (mut ok, mut warn, mut fail) = (0usize, 0usize, 0usize);
        for check in &self.checks {
            match check.status {
                Status::Ok => ok += 1,
                Status::Warn => warn += 1,
                Status::Fail => fail += 1,
            }
            out.push_str(&format!(
                "  [{:<4}] {}: {}\n",
                check.status.label(),
                check.name,
                check.detail
            ));
        }
        let summary = if fail > 0 { "FAIL" } else { "OK" };
        out.push_str(&format!("Summary: {summary} ({ok} ok, {warn} warn, {fail} fail)\n"));
        out
    }
}

/// Resolve the Python runtime from:
/// 1. the bundled Python path (`brain::bundled_python`)
/// 2. `FREEFALL_PYTHON` environment variable
/// 3. `.venv\Scripts\python.exe` in an ancestor of `exe`
pub fn find_python(
    bundled: Option<PathBuf>,
    exe: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> Option<(PathBuf, &'static str)> {
    if let Some(p) = bundled {
        return Some((p, "bundled"));
    }
    if let Some(val) = env("FREEFALL_PYTHON").filter(|v| !v.trim().is_empty()) {
        let path = PathBuf::from(val.trim());
        if exists(&path) {
            return Some((path, "FREEFALL_PYTHON"));
        }
    }
    let mut dir = exe.parent();
    while let Some(d) = dir {
        let candidate = d.join(".venv").join("Scripts").join("python.exe");
        if exists(&candidate) {
            return Some((candidate, ".venv"));
        }
        dir = d.parent();
    }
    None
}

fn check_python(
    bundled: Option<PathBuf>,
    exe: &Path,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
) -> (Check, Option<PathBuf>) {
    match find_python(bundled, exe, env, exists) {
        Some((path, source)) => (
            Check {
                name: "Python runtime",
                status: Status::Ok,
                detail: format!("{} ({source})", path.display()),
            },
            Some(path),
        ),
        None => {
            let detail = match env("FREEFALL_PYTHON").filter(|v| !v.trim().is_empty()) {
                Some(configured) => format!(
                    "not found (FREEFALL_PYTHON={} does not exist, and no bundled or .venv Python found)",
                    configured.trim()
                ),
                None => "not found (no bundled Python, FREEFALL_PYTHON unset, no .venv\\Scripts\\python.exe)".into(),
            };
            (
                Check {
                    name: "Python runtime",
                    status: Status::Fail,
                    detail,
                },
                None,
            )
        }
    }
}

fn run_brain_import(python: &Path) -> Result<(), String> {
    let output = Command::new(python)
        .args(["-I", "-B", "-c", "import freefall.cli"])
        .output()
        .map_err(|e| format!("failed to run {}: {e}", python.display()))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first_line = stderr.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let code = output
        .status
        .code()
        .map(|c| format!("exit code {c}"))
        .unwrap_or_else(|| "terminated by signal".into());
    if first_line.is_empty() {
        Err(format!("import freefall.cli failed ({code})"))
    } else {
        Err(format!("import freefall.cli failed ({code}): {first_line}"))
    }
}

fn check_brain_import(python: Option<&Path>, importer: &dyn Fn(&Path) -> Result<(), String>) -> Check {
    let Some(py) = python else {
        return Check {
            name: "Brain import",
            status: Status::Fail,
            detail: "skipped (no Python runtime found)".into(),
        };
    };
    match importer(py) {
        Ok(()) => Check {
            name: "Brain import",
            status: Status::Ok,
            detail: "import freefall.cli succeeded".into(),
        },
        Err(err) => Check {
            name: "Brain import",
            status: Status::Fail,
            detail: err,
        },
    }
}

fn find_agy_on_path(env: &dyn Fn(&str) -> Option<String>, exists: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let path_var = env("PATH")?;
    let candidates = if cfg!(windows) {
        &["agy.exe", "agy.cmd", "agy.bat", "agy"][..]
    } else {
        &["agy"][..]
    };
    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for name in candidates {
            let candidate = dir.join(name);
            if exists(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn check_agy(env: &dyn Fn(&str) -> Option<String>, exists: &dyn Fn(&Path) -> bool) -> Check {
    match find_agy_on_path(env, exists) {
        Some(path) => Check {
            name: "agy CLI",
            status: Status::Ok,
            detail: format!("found at {}", path.display()),
        },
        None => Check {
            name: "agy CLI",
            status: Status::Warn,
            detail: "not found on PATH".into(),
        },
    }
}

fn check_settings(env: &dyn Fn(&str) -> Option<String>, exists: &dyn Fn(&Path) -> bool) -> Check {
    let Some(appdata) = env("APPDATA").filter(|v| !v.trim().is_empty()) else {
        return Check {
            name: "Settings file",
            status: Status::Warn,
            detail: "APPDATA is not set".into(),
        };
    };
    let root = PathBuf::from(appdata.trim());
    let primary = root.join("ARGUS").join("app.txt");
    let legacy = root.join("Freefall").join("app.txt");
    let has_primary = exists(&primary);
    let has_legacy = exists(&legacy);
    match (has_primary, has_legacy) {
        (true, true) => Check {
            name: "Settings file",
            status: Status::Ok,
            detail: format!("{} (legacy {} also present)", primary.display(), legacy.display()),
        },
        (true, false) => Check {
            name: "Settings file",
            status: Status::Ok,
            detail: primary.display().to_string(),
        },
        (false, true) => Check {
            name: "Settings file",
            status: Status::Warn,
            detail: format!(
                "using legacy fallback {} ({} not found)",
                legacy.display(),
                primary.display()
            ),
        },
        (false, false) => Check {
            name: "Settings file",
            status: Status::Warn,
            detail: format!(
                "none found (checked {} and {}; defaults will be used)",
                primary.display(),
                legacy.display()
            ),
        },
    }
}

/// Report only whether each API key env var is set or unset. Never includes values.
pub fn check_api_keys(env: &dyn Fn(&str) -> Option<String>) -> Check {
    let mut any_set = false;
    let mut parts = Vec::with_capacity(API_KEY_ENVS.len());
    for &name in API_KEY_ENVS {
        let is_set = env(name).is_some_and(|v| !v.trim().is_empty());
        if is_set {
            any_set = true;
            parts.push(format!("{name}=set"));
        } else {
            parts.push(format!("{name}=unset"));
        }
    }
    Check {
        name: "API keys",
        status: if any_set { Status::Ok } else { Status::Warn },
        detail: parts.join(", "),
    }
}

/// Verify the local Nemotron 3.5 Streaming 600M STT model pack files exist.
fn check_nemotron_stt(env: &dyn Fn(&str) -> Option<String>, exists: &dyn Fn(&Path) -> bool) -> Check {
    let Some(local) = env("LOCALAPPDATA").filter(|v| !v.trim().is_empty()) else {
        return Check {
            name: "Nemotron STT",
            status: Status::Warn,
            detail: "LOCALAPPDATA is not set".into(),
        };
    };
    let root = PathBuf::from(local.trim());
    let required = ["encoder.onnx", "decoder.onnx", "joiner.onnx", "tokens.txt"];
    for brand in ["ARGUS", "Freefall"] {
        let dir = root.join(brand).join("speech").join("nemotron");
        if required.iter().all(|f| exists(&dir.join(f))) {
            return Check {
                name: "Nemotron STT",
                status: Status::Ok,
                detail: format!("installed at {}", dir.display()),
            };
        }
    }
    Check {
        name: "Nemotron STT",
        status: Status::Warn,
        detail: "missing (expected encoder.onnx, decoder.onnx, joiner.onnx, tokens.txt under speech\\nemotron)".into(),
    }
}

fn check_brain_port(addr: SocketAddr, is_listening: &dyn Fn(SocketAddr) -> bool) -> Check {
    if is_listening(addr) {
        Check {
            name: "Brain port",
            status: Status::Ok,
            detail: format!("{addr} is listening"),
        }
    } else {
        Check {
            name: "Brain port",
            status: Status::Warn,
            detail: format!("{addr} is not listening"),
        }
    }
}

/// Run all diagnostics using injected probes.
pub fn run_with(
    exe: &Path,
    bundled: Option<PathBuf>,
    brain_addr: SocketAddr,
    env: &dyn Fn(&str) -> Option<String>,
    exists: &dyn Fn(&Path) -> bool,
    importer: &dyn Fn(&Path) -> Result<(), String>,
    is_listening: &dyn Fn(SocketAddr) -> bool,
) -> Report {
    let (python_check, python_path) = check_python(bundled, exe, env, exists);
    let import_check = check_brain_import(python_path.as_deref(), importer);
    let agy_check = check_agy(env, exists);
    let settings_check = check_settings(env, exists);
    let keys_check = check_api_keys(env);
    let stt_check = check_nemotron_stt(env, exists);
    let port_check = check_brain_port(brain_addr, is_listening);
    Report {
        checks: vec![
            python_check,
            import_check,
            agy_check,
            settings_check,
            keys_check,
            stt_check,
            port_check,
        ],
    }
}

/// Run all diagnostics against the current environment.
pub fn run() -> Report {
    let exe = std::env::current_exe().unwrap_or_default();
    let bundled = crate::brain::bundled_python(&exe);
    let env = |k: &str| std::env::var(k).ok();
    let exists = |p: &Path| p.is_file();
    run_with(
        &exe,
        bundled,
        DEFAULT_BRAIN_ADDR,
        &env,
        &exists,
        &run_brain_import,
        &crate::brain::listening,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn nemotron_stt_check_finds_complete_pack_and_warns_when_incomplete() {
        let env = |k: &str| (k == "LOCALAPPDATA").then(|| r"C:\Users\Test\AppData\Local".to_string());
        let complete = |p: &Path| {
            let s = p.to_string_lossy();
            s.contains(r"Freefall\speech\nemotron")
                && ["encoder.onnx", "decoder.onnx", "joiner.onnx", "tokens.txt"]
                    .iter()
                    .any(|f| s.ends_with(f))
        };
        let ok = check_nemotron_stt(&env, &complete);
        assert_eq!(ok.status, Status::Ok);
        assert!(ok.detail.contains("nemotron"));

        let missing = |_: &Path| false;
        let warn = check_nemotron_stt(&env, &missing);
        assert_eq!(warn.status, Status::Warn);
        assert!(warn.detail.contains("missing"));
    }

    #[test]
    fn format_and_exit_code_for_ok_and_warn_only() {
        let report = Report {
            checks: vec![
                Check {
                    name: "Python runtime",
                    status: Status::Ok,
                    detail: "python.exe (bundled)".into(),
                },
                Check {
                    name: "agy CLI",
                    status: Status::Warn,
                    detail: "not found on PATH".into(),
                },
            ],
        };
        assert!(!report.has_failures());
        assert_eq!(report.exit_code(), 0);
        let text = report.format();
        assert!(text.contains("ARGUS Doctor"), "{text}");
        assert!(text.contains("[OK  ] Python runtime: python.exe (bundled)"), "{text}");
        assert!(text.contains("[WARN] agy CLI: not found on PATH"), "{text}");
        assert!(text.contains("Summary: OK (1 ok, 1 warn, 0 fail)"), "{text}");
    }

    #[test]
    fn format_and_exit_code_when_any_check_fails() {
        let report = Report {
            checks: vec![
                Check {
                    name: "Python runtime",
                    status: Status::Ok,
                    detail: "python.exe".into(),
                },
                Check {
                    name: "Brain import",
                    status: Status::Fail,
                    detail: "ModuleNotFoundError: freefall".into(),
                },
            ],
        };
        assert!(report.has_failures());
        assert_eq!(report.exit_code(), 1);
        let text = report.format();
        assert!(
            text.contains("[FAIL] Brain import: ModuleNotFoundError: freefall"),
            "{text}"
        );
        assert!(text.contains("Summary: FAIL (1 ok, 0 warn, 1 fail)"), "{text}");
    }

    #[test]
    fn api_key_check_never_prints_secret_values() {
        let secrets = [
            ("GEMINI_API_KEY", "sk-gemini-super-secret-value-1"),
            ("OPENAI_API_KEY", "sk-openai-super-secret-value-2"),
            ("ANTHROPIC_API_KEY", "sk-anthropic-super-secret-value-3"),
            ("OPENROUTER_API_KEY", "sk-openrouter-super-secret-value-4"),
            ("NVIDIA_API_KEY", "nvapi-super-secret-value-5"),
        ];
        let env = |k: &str| {
            secrets
                .iter()
                .find(|(name, _)| *name == k)
                .map(|(_, val)| (*val).to_string())
        };
        let check = check_api_keys(&env);
        assert_eq!(check.status, Status::Ok);
        for (name, secret) in secrets {
            assert!(check.detail.contains(&format!("{name}=set")), "{}", check.detail);
            assert!(
                !check.detail.contains(secret),
                "secret value for {name} leaked into output: {}",
                check.detail
            );
        }
    }

    #[test]
    fn api_key_check_warns_when_all_unset_and_ignores_blank() {
        let env = |k: &str| (k == "OPENAI_API_KEY").then(|| "   ".to_string());
        let check = check_api_keys(&env);
        assert_eq!(check.status, Status::Warn);
        for name in API_KEY_ENVS {
            assert!(check.detail.contains(&format!("{name}=unset")), "{}", check.detail);
        }
    }

    #[test]
    fn run_with_reports_missing_python_and_skips_import() {
        let report = run_with(
            Path::new(r"C:\nonexistent\argus.exe"),
            None,
            DEFAULT_BRAIN_ADDR,
            &empty_env,
            &|_| false,
            &|_| panic!("importer should not be called when python is missing"),
            &|_| false,
        );
        assert!(report.has_failures());
        assert_eq!(report.exit_code(), 1);
        assert_eq!(report.checks[0].status, Status::Fail);
        assert_eq!(report.checks[1].status, Status::Fail);
        assert!(report.checks[1].detail.contains("skipped"));
        assert_eq!(report.checks[2].status, Status::Warn);
        assert_eq!(report.checks[3].status, Status::Warn);
        assert_eq!(report.checks[4].status, Status::Warn);
        assert_eq!(report.checks[5].status, Status::Warn);
        assert_eq!(report.checks[6].status, Status::Warn);
    }

    #[test]
    fn run_with_all_healthy_returns_zero() {
        let bundled = PathBuf::from(r"C:\Program Files\ARGUS\brain\python\python.exe");
        let appdata = r"C:\Users\Test\AppData\Roaming";
        let localappdata = r"C:\Users\Test\AppData\Local";
        let primary_settings = PathBuf::from(appdata).join("ARGUS").join("app.txt");
        let nemotron_dir = PathBuf::from(localappdata)
            .join("ARGUS")
            .join("speech")
            .join("nemotron");
        let agy_dir = PathBuf::from(r"C:\Tools");
        let agy_path = agy_dir.join(if cfg!(windows) { "agy.exe" } else { "agy" });
        let env = |k: &str| match k {
            "APPDATA" => Some(appdata.to_string()),
            "LOCALAPPDATA" => Some(localappdata.to_string()),
            "PATH" => Some(agy_dir.display().to_string()),
            "NVIDIA_API_KEY" => Some("nvapi-do-not-print".into()),
            _ => None,
        };
        let exists = |p: &Path| {
            p == primary_settings
                || p == agy_path
                || (p.parent() == Some(nemotron_dir.as_path())
                    && matches!(
                        p.file_name().and_then(|n| n.to_str()),
                        Some("encoder.onnx" | "decoder.onnx" | "joiner.onnx" | "tokens.txt")
                    ))
        };
        let report = run_with(
            Path::new(r"C:\Program Files\ARGUS\bin\argus.exe"),
            Some(bundled),
            DEFAULT_BRAIN_ADDR,
            &env,
            &exists,
            &|_| Ok(()),
            &|_| true,
        );
        assert!(!report.has_failures());
        assert_eq!(report.exit_code(), 0);
        let text = report.format();
        assert!(!text.contains("nvapi-do-not-print"), "{text}");
        assert!(text.contains("Summary: OK (7 ok, 0 warn, 0 fail)"), "{text}");
    }

    #[test]
    fn settings_check_reports_legacy_fallback() {
        let appdata = r"C:\Users\Test\AppData\Roaming";
        let legacy = PathBuf::from(appdata).join("Freefall").join("app.txt");
        let env = |k: &str| (k == "APPDATA").then(|| appdata.to_string());
        let check = check_settings(&env, &|p| p == legacy);
        assert_eq!(check.status, Status::Warn);
        assert!(check.detail.contains("legacy fallback"), "{}", check.detail);
        assert!(check.detail.contains("Freefall"), "{}", check.detail);
    }

    #[test]
    fn find_python_prefers_bundled_then_env_then_venv() {
        let exe = Path::new(r"C:\repo\clients\target\debug\argus.exe");
        let env_py = PathBuf::from(r"C:\custom\python.exe");
        let venv_py = PathBuf::from(r"C:\repo\.venv\Scripts\python.exe");
        let env = |k: &str| (k == "FREEFALL_PYTHON").then(|| env_py.display().to_string());

        let bundled = PathBuf::from(r"C:\install\brain\python\python.exe");
        assert_eq!(
            find_python(Some(bundled.clone()), exe, &env, &|_| true),
            Some((bundled, "bundled"))
        );
        assert_eq!(
            find_python(None, exe, &env, &|p| p == env_py || p == venv_py),
            Some((env_py.clone(), "FREEFALL_PYTHON"))
        );
        assert_eq!(
            find_python(None, exe, &empty_env, &|p| p == venv_py),
            Some((venv_py, ".venv"))
        );
        assert_eq!(find_python(None, exe, &env, &|_| false), None);
    }
}
