//! Local desktop target resolution for both the fast path and brain commands.

use std::env;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf, Prefix};

use freefall_client_core::backend::Opened;
use freefall_client_core::privacy::TargetBinding;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM_READ};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6432KEY,
    RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Programs, IShellLinkW,
    KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellExecuteW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, Interface, PCWSTR, w};

use crate::jarvis::{ActionKind, FastAction, is_open_candidate, planner_open_alias};

enum Target {
    App(PathBuf),
    Folder(PathBuf),
    File(PathBuf),
    Protocol(String, Opened),
}

pub(crate) fn resolve_app_path(name: &str) -> Result<PathBuf, String> {
    match resolve_candidate(name, &[], false, &|| false)? {
        Target::App(path) => Ok(path),
        _ => Err("open_not_found".into()),
    }
}

pub(crate) fn open_local(action: &FastAction, cancelled: impl Fn() -> bool) -> Result<(), String> {
    if let ActionKind::SearchFiles { all_drives } = action.kind {
        if cancelled() {
            return Err("Request cancelled".into());
        }
        // search-ms: is not registered on all Windows builds. Open a new
        // Explorer window with fixed arguments. Only its UIA search control
        // receives the query, never a command line, address bar or shell URL.
        let windows =
            known_folder(&windows::Win32::UI::Shell::FOLDERID_Windows).ok_or("Cannot locate Windows Explorer")?;
        std::process::Command::new(windows.join("explorer.exe"))
            .args([
                "/n,",
                if all_drives {
                    "shell:MyComputerFolder"
                } else {
                    "shell:UsersFilesFolder"
                },
            ])
            .spawn()
            .map_err(|_| "Could not open an Explorer search window")?;
        return Ok(());
    }
    let target = resolve_action(action, true, &cancelled)?;
    launch(target, &cancelled).map(|_| ())
}

pub(crate) fn open_for_client(
    name: &str,
    binding: Option<TargetBinding>,
    cancelled: impl Fn() -> bool,
) -> Result<Opened, String> {
    let name = name.trim();
    let target = if let Some(binding) = binding {
        // A private session can only reopen the exact executable of its live binding.
        // Looking it up by name could resolve an unrelated process or shortcut.
        let image = (super::probe::start_time(binding.pid) == Some(binding.start_time))
            .then(|| super::probe::image_path(binding.pid))
            .flatten()
            .and_then(|path| safe_exe(Path::new(&path), false))
            .filter(|path| {
                path.file_stem().and_then(|stem| stem.to_str()).is_some_and(|stem| {
                    let name = name.to_ascii_lowercase();
                    stem.eq_ignore_ascii_case(name.strip_suffix(".exe").unwrap_or(&name))
                })
            })
            .ok_or("off_target_app")?;
        Target::App(image)
    } else if let Some(action) = planner_open_alias(name) {
        resolve_action(&action, false, &cancelled)?
    } else {
        resolve_candidate(name, &[], false, &cancelled)?
    };
    launch(target, &cancelled)
}

fn resolve_action(action: &FastAction, direct: bool, cancelled: &dyn Fn() -> bool) -> Result<Target, String> {
    let name = &action.target;
    if action.kind == ActionKind::OpenUrl {
        if name.starts_with("https://") {
            return Ok(Target::Protocol(name.clone(), Opened::Url));
        }
        return Err("open_not_found".into());
    }
    if matches!(
        name.as_str(),
        "ms-settings:" | "ms-settings:sound" | "ms-settings:bluetooth" | "spotify:" | "discord:" | "whatsapp:"
    ) {
        return Ok(Target::Protocol(name.clone(), Opened::App(action.subject.clone())));
    }
    let labels: Vec<&str> = std::iter::once(action.subject.as_str())
        .chain(action.verify_titles.iter().copied())
        .collect();
    // An explicitly named local shell alias can open a blank terminal. The
    // model cannot launch command interpreters, and no arguments are passed.
    let permit_shell = direct && matches!(name.as_str(), "cmd" | "powershell" | "wt");
    resolve_candidate(name, &labels, permit_shell, cancelled)
}

fn resolve_candidate(
    name: &str,
    labels: &[&str],
    permit_shell: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<Target, String> {
    if !is_open_candidate(name) {
        return Err("open_not_found".into());
    }
    let path = Path::new(name);
    if path.is_absolute() {
        return file_target(path).ok_or_else(|| "open_not_found".into());
    }
    let folders = [&FOLDERID_Documents, &FOLDERID_Desktop, &FOLDERID_Downloads];
    let lower = name.to_ascii_lowercase();
    if let Some(folder) = match lower.as_str() {
        "documents" | "my documents" => Some(folders[0]),
        "desktop" => Some(folders[1]),
        "downloads" => Some(folders[2]),
        _ => None,
    } {
        return known_folder(folder)
            .map(Target::Folder)
            .ok_or_else(|| "open_not_found".into());
    }
    if document(path) {
        let found = unique_path(
            folders
                .into_iter()
                .filter_map(known_folder)
                .filter_map(|folder| canonical_local(&folder.join(path)))
                .filter(|path| path.is_file() && document(path)),
        )?;
        return Ok(Target::File(found));
    }
    let suffix = path.extension().and_then(|ext| ext.to_str());
    if suffix.is_some_and(|ext| !ext.eq_ignore_ascii_case("exe")) || (!permit_shell && command_host(path)) {
        return Err("open_not_found".into());
    }
    let exe = if suffix.is_some() {
        name.to_owned()
    } else {
        format!("{name}.exe")
    };
    let base = lower.strip_suffix(".exe").unwrap_or(&lower);
    // Prefer the system copy for known Windows utilities rather than a same-name PATH entry.
    if matches!(
        base,
        "notepad" | "calc" | "explorer" | "mspaint" | "taskmgr" | "cmd" | "powershell"
    ) && let Some(windows) = env::var_os("SystemRoot").map(PathBuf::from)
    {
        for directory in ["System32", "System32\\WindowsPowerShell\\v1.0", ""] {
            if let Some(path) = safe_exe(&windows.join(directory).join(&exe), permit_shell) {
                return Ok(Target::App(path));
            }
        }
    }
    let mut candidates = app_paths(&exe);
    if let Some(path) = env::var_os("PATH") {
        candidates.extend(
            env::split_paths(&path)
                .filter(|dir| is_local_path(dir))
                .map(|dir| dir.join(&exe)),
        );
    }
    candidates.extend(start_menu_targets(base, labels, cancelled));
    unique_path(candidates.iter().filter_map(|path| safe_exe(path, permit_shell))).map(Target::App)
}

fn file_target(path: &Path) -> Option<Target> {
    let path = canonical_local(path)?;
    if path.is_dir() {
        Some(Target::Folder(path))
    } else if path.is_file() && document(&path) {
        Some(Target::File(path))
    } else {
        None
    }
}

fn is_local_path(path: &Path) -> bool {
    path.is_absolute()
        && matches!(path.components().next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
}

fn canonical_local(path: &Path) -> Option<PathBuf> {
    if !is_local_path(path) {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    let text = canonical.to_str()?;
    let local = Path::new(text.strip_prefix(r"\\?\").unwrap_or(text));
    is_local_path(local).then(|| local.to_path_buf())
}

fn document(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some(
            "txt"
                | "md"
                | "csv"
                | "json"
                | "log"
                | "pdf"
                | "docx"
                | "xlsx"
                | "pptx"
                | "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "bmp"
                | "wav"
                | "mp3"
                | "mp4"
        )
    )
}

fn command_host(path: &Path) -> bool {
    matches!(
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some(
            "cmd"
                | "powershell"
                | "pwsh"
                | "windowsterminal"
                | "wt"
                | "conhost"
                | "wscript"
                | "cscript"
                | "mshta"
                | "rundll32"
                | "regsvr32"
                | "msiexec"
                | "bash"
                | "wsl"
                | "python"
                | "pythonw"
                | "node"
                | "reg"
                | "forfiles"
                | "schtasks"
                | "runas"
        )
    )
}

fn safe_exe(path: &Path, permit_shell: bool) -> Option<PathBuf> {
    let path = canonical_local(path)?;
    (path.is_file()
        && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        && (permit_shell || !command_host(&path)))
    .then_some(path)
}

fn unique_path(paths: impl IntoIterator<Item = PathBuf>) -> Result<PathBuf, String> {
    let mut paths = paths.into_iter();
    let first = paths.next().ok_or("open_not_found")?;
    let compare = first.to_string_lossy().to_lowercase();
    if paths.any(|path| path.to_string_lossy().to_lowercase() != compare) {
        return Err("More than one local target has that name. Use a more specific name.".into());
    }
    Ok(first)
}

fn app_paths(exe: &str) -> Vec<PathBuf> {
    let key = HSTRING::from(format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe}"));
    let mut results = Vec::new();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY] {
            let mut wide = vec![0u16; 32_768];
            let mut size = (wide.len() * size_of::<u16>()) as u32;
            // SAFETY: the registry writes at most `size` bytes into the caller's buffer.
            let status = unsafe {
                RegGetValueW(
                    root,
                    &key,
                    PCWSTR::null(),
                    RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | view,
                    None,
                    Some(wide.as_mut_ptr().cast()),
                    Some(&mut size),
                )
            };
            if status == ERROR_SUCCESS
                && let Some(path) = wide_text(&wide)
            {
                results.push(PathBuf::from(path.trim_matches('"')));
            }
        }
    }
    results
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: SHGetKnownFolderPath returns a NUL-terminated string allocated by COM.
    let text = unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let result = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        result.ok()?
    };
    canonical_local(Path::new(&text))
}

fn start_menu_targets(base: &str, labels: &[&str], cancelled: &dyn Fn() -> bool) -> Vec<PathBuf> {
    let mut pending: Vec<_> = [&FOLDERID_Programs, &FOLDERID_CommonPrograms]
        .into_iter()
        .filter_map(known_folder)
        .collect();
    let mut results = Vec::new();
    while let Some(dir) = pending.pop() {
        if cancelled() {
            break;
        }
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            if cancelled() {
                return results;
            }
            let Ok(metadata) = entry.metadata() else { continue };
            // Avoid junctions/symlinks, including user-installed cycles or network redirects.
            if metadata.file_attributes() & 0x400 != 0 {
                continue;
            }
            let path = entry.path();
            if metadata.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                && path.file_stem().and_then(|stem| stem.to_str()).is_some_and(|stem| {
                    stem.eq_ignore_ascii_case(base) || labels.iter().any(|label| stem.eq_ignore_ascii_case(label))
                })
                && let Some(target) = read_link_target(&path)
            {
                results.push(target);
            }
        }
    }
    results
}

fn read_link_target(path: &Path) -> Option<PathBuf> {
    let path = HSTRING::from(path.to_str()?);
    let mut destination = vec![0u16; 32_768];
    let mut first_argument = [0u16; 2];
    // SAFETY: this loads shortcut metadata into a COM object without resolving or opening the link.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>().ok()?.Load(&path, STGM_READ).ok()?;
        link.GetArguments(&mut first_argument).ok()?;
        if first_argument[0] != 0 {
            return None;
        }
        link.GetPath(&mut destination, std::ptr::null_mut(), 0).ok()?;
    }
    Some(PathBuf::from(wide_text(&destination)?))
}

fn wide_text(buffer: &[u16]) -> Option<String> {
    let end = buffer.iter().position(|&unit| unit == 0)?;
    (end > 0).then(|| String::from_utf16(&buffer[..end]).ok()).flatten()
}

fn launch(target: Target, cancelled: &dyn Fn() -> bool) -> Result<Opened, String> {
    let (path, result, working_directory) = match &target {
        Target::App(app) => {
            let name = app.file_stem().and_then(|stem| stem.to_str()).ok_or("open_not_found")?;
            let directory = app.parent().and_then(Path::to_str).map(HSTRING::from);
            (
                app.to_str().ok_or("open_not_found")?,
                Opened::App(name.into()),
                directory,
            )
        }
        Target::Folder(path) => (path.to_str().ok_or("open_not_found")?, Opened::Folder, None),
        Target::File(path) => (path.to_str().ok_or("open_not_found")?, Opened::File, None),
        Target::Protocol(uri, kind) => (
            uri.as_str(),
            match kind {
                Opened::App(name) => Opened::App(name.clone()),
                _ => Opened::Url,
            },
            None,
        ),
    };
    let file = HSTRING::from(path);
    let directory = working_directory
        .as_ref()
        .map_or(PCWSTR::null(), |directory| PCWSTR(directory.as_ptr()));
    if cancelled() {
        return Err("Request cancelled".into());
    }
    // SAFETY: use a single resolved target and no parameters; never invoke a shell command string.
    let status = unsafe { ShellExecuteW(None, w!("open"), &file, PCWSTR::null(), directory, SW_SHOWNORMAL) }.0 as isize;
    if status <= 32 {
        return Err(format!(
            "Windows could not open the local target (shell error {status})"
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_names_fail_and_duplicate_candidates_are_allowed() {
        let path = PathBuf::from(r"C:\Example\editor.exe");
        assert_eq!(unique_path([path.clone(), path.clone()]), Ok(path.clone()));
        let other = PathBuf::from(r"D:\Other\editor.exe");
        assert!(unique_path([path, other]).is_err());
    }

    #[test]
    fn arbitrary_code_carriers_and_network_paths_cannot_be_opened_as_documents() {
        for file in [
            "shell.exe",
            "commands.cmd",
            "shortcut.lnk",
            "macro.docm",
            "script.ps1",
            "link.url",
            "installer.msi",
        ] {
            assert!(!document(Path::new(file)), "{file}");
        }
        assert!(document(Path::new("REPORT.PDF")));
        assert!(command_host(Path::new("PowerShell.EXE")));
        assert!(!is_local_path(Path::new(r"\\network\remote\notes.txt")));
        assert!(!is_local_path(Path::new(r"D:relative.txt")));
    }
}
