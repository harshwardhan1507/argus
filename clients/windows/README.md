# ARGUS for Windows

The Windows client: the shared Rust core (`../core`) plus real Windows
backends. One binary, `argus-windows`, talks to the brain over the loopback
WebSocket (keeping the internal `freefall-windows` protocol/crate name for
compatibility with the brain).

```
argus-windows [--brain ws://127.0.0.1:8765/v1/session] [--text "..."]
              [--mode dry-run|background|guide] [--private APP] [--seconds N]
argus-windows --fake ...      # fake backends, any OS: nothing captured or touched
```

Dry-run is the default. Full screen is the default capture scope; `--private
APP` (the executable name, e.g. `notepad`) binds the session to the topmost
running instance of that app (pid plus process creation time). Background
mode needs `--private APP`: it only acts on the bound app, and a full-screen
session binds none. The client prints what it shares before the first
frame. Windows can show a yellow capture border. This client requests
borderless capture once per process and keeps the border if access is denied.
`--private WindowsTerminal` is refused: its tabs can hold other
programs, so the agent could see or type into the wrong one. Start a shell in
a console window of its own (`conhost.exe powershell`) and name the shell.
A Store app is found by its own executable (`Notepad`, `CalculatorApp`), not by
ApplicationFrameHost, which draws every Store app's frame:
`--private ApplicationFrameHost` is refused for that reason. When no window
matches, the error lists the visible windows it considered (title, executable
file name, and why each did not count); titles can name your files, so edit
them before sharing that list.
Esc twice stops everything.

Command results and replies go to stdout. The exit status is 0 when the task
is done, when you stopped it with Esc twice, or when there was no `--text`
(a connection check); 1 when the brain stopped the task, `--seconds` ran out
first or the run failed (no brain, for one), with the reason on stderr; 2 for bad arguments, including a blank
`--text`. The Linux client (`freefall-linux`) shares this runner.

If every build script fails on Windows with `LNK1104: cannot open file
...build_script_build-*.exe`, the checkout path is too long: files under
`clients\target` add about 130 characters, and the linker cannot open paths
over 260. Clone to a shorter path, or point Cargo at a short folder for the
session:

```powershell
$env:CARGO_TARGET_DIR = "C:\ft"
```

## The app (`argus-app`)

`argus-app` is the same client with a window:

- **Icon in the notification area.** The app starts in the tray. Click the icon
  to open Settings, or right-click for Quit. Closing Settings leaves the app in the tray.
- **Ask field and history.** Type a request and press Enter; replies,
  results and errors are listed below it. Stop ends the task.
- **Mode.** Background (the default), Dry-run and Guide; Drive appears only
  after "Allow Drive mode" is checked, saved and confirmed once.
- **Confirmations.** When the brain asks before a send, delete, payment or
  password, a small window counts down (3 s, as the macOS default). Now does
  it; Cancel, closing the window or the end of the countdown does not.
  Esc twice or a takeover while it waits turns a Now into a no.
- **Companion.** A dot and the command's text show where each pointer
  command acts, before it runs; hidden when the task ends.
- **Push to talk.** Tap Ctrl+Shift+Space (Ctrl+Space if another app registered
  the preferred shortcut) to start. Pause to end the utterance, tap again to submit,
  or hold the shortcut and release it. The desktop transcribes it on the computer.
- **Model and key.** The model (`vendor:model`, `fake:demo` by default) is
  saved in `%APPDATA%\ARGUS\app.txt` (if missing, ARGUS reads
  `%APPDATA%\Freefall\app.txt` non-destructively as an initial fallback).
  Keys go to Windows Credential Manager as `ARGUS:<ENV NAME>` and are handed
  only to the brain this app starts, as its environment (never written to a
  file or sent anywhere). API keys saved under the legacy `Freefall:<ENV NAME>`
  prefix are not migrated automatically and must be re-entered in Settings.
- **The brain.** When nothing answers on `127.0.0.1:8765`, the app starts the
  installed brain (`brain\python\python.exe -I -B -m freefall.cli serve`, next
  to `bin\`), or, from a source checkout, the Python in `FREEFALL_PYTHON`,
  and stops it on Quit. A listener already on port 8765 is refused. Each
  connection uses a fresh nonce and mutual HMAC owner proofs before any
  screen, audio or commands; the owner token stays in the child environment
  and private helper pipes, never arguments or WebSocket messages.
- **Disclosure.** Before sharing a request with a hosted service, the app
  shows who receives the screen and text and asks you to accept those recipients.
  Spoken requests are transcribed locally before any transcript is shared.

- **Which app.** "Private mode" names one app (as `--private`): only its
  windows are captured and read. Without one, Background works in the app
  that was in front when you asked (clicked the icon or held the talk keys),
  sharing and reading only that app; Dry-run and Guide share the full screen.
- **Spoken replies.** Off by default; when on, replies are spoken with the
  Windows voice on this computer (no network). The talk keys or Stop
  silence it.
- **Offline dictation.** The desktop prefers a downloaded Freefall speech
  model when the brain has the `local-stt` extra. The MSI uses the installed
  Windows English System.Speech recognizer when no Freefall model is available.
  Both transcribe without an API key. Use **Voice Diagnostics** to select a
  microphone, check engine readiness, tune endpointing, or test a spoken
  command. [Live tests and timeout audit](../../docs/windows-voice-diagnostics.md).
- **Guide ink.** `circle`, `arrow`, `highlight` and `clear` are drawn on a
  click-through layer over all monitors, until `clear`, the next ask or Stop.
- **Install.** The MSI puts `argus-app.exe` next to `argus-windows.exe`
  in `bin\` (with `argus.cmd` and `argus-brain.cmd` shims on PATH) and adds
  Start menu shortcuts "ARGUS App" and "ARGUS" (the launcher).

Freefall's own windows (the window, the confirmation, the companion and the
ink) are excluded from screen capture (`WDA_EXCLUDEFROMCAPTURE`), so the
model never sees them. Frames are sent only while a task runs.

## What each part does

| Part | Windows API | Decisions (tested on any OS) |
|---|---|---|
| Process identity, window list | `OpenProcess` + `GetProcessTimes` (exited processes refused), `EnumWindows`, `IsWindowVisible`, `IsIconic`, `DWMWA_CLOAKED`, `DWMWA_EXTENDED_FRAME_BOUNDS` | `winlist.rs` |
| Capture, full screen | Windows.Graphics.Capture monitor item, D3D11 staging readback, WIC JPEG | `frame.rs` (crop, fit the longer edge to 1920) |
| Capture, Private mode | one capture item per top-level window of the target, composited on black; no window or a failed window capture means no frame; `Frame.owner` is the target | `frame.rs` (composite), `winlist.rs` (paint order) |
| Accessibility | `IUIAutomation`, `ElementFromHandleBuildCache` on the target's windows, one cache request (control view, subtree) | `uia.rs` (`to_ax`, rect mapping, re-locating an element) |
| Password manager windows (desktop apps) | The visible part blacked out of every frame before JPEG, full screen and Private mode: windows whose app image (QueryFullProcessImageNameW) is 1Password, Bitwarden, KeePassXC, KeePass, Dashlane, LastPass, Proton Pass or CredentialUIBroker, and Explorer's window titled exactly "Credential Manager"; a window above covers it unless it is layered, click-through (WS_EX_LAYERED, WS_EX_TRANSPARENT) or left out of capture (GetWindowDisplayAffinity); the list is read before and after each grab; `--show-password-managers` turns it off | `winlist.rs` (`password_manager_rects`), `win/capture.rs` |
| Secure fields | `IsPassword` cached; the value is never in the cache request and is read afterwards for plain fields only, never for a password field or under one; a password field is never acted on by element | `uia.rs` (`reads_value`, `plan_act`) |
| Act, background | `InvokePattern`, `TogglePattern`, `SelectionItemPattern`, `ExpandCollapsePattern`, `ValuePattern.SetValue`, `SetFocus`; raw lines as messages posted to the target's own windows (`WindowFromPoint` checked against the target; keys go to the target thread's focus or caret window, and a focus, caret or active window of another process (a WebView2 or browser embed) refuses the line with `off_target_window`; with neither, the window of the last `click` or `double` line (a drag, hold or scroll never sets it) or a unique visible writable `Edit`/`RichEdit*` child such as Windows 11 Notepad's `RichEditD2DPT`, never guessing across multiple fields; a window beyond focus and caret that is, holds or may be a password field (`ES_PASSWORD` on any edit by its real class, so WinForms and VCL too, or UIA `IsPassword` on it or inside it; unreadable counts as one) refuses the line rather than sending it to another field, and a click on the top window itself or on a window that is gone falls back to the active window (UIA calls time out after 2 s, and a hung app counts as unreadable); plain text typing is read back through UIA `TextPattern`/`ValuePattern` afterwards, never from a password field or one under it: text that changed in any way counts as delivered (autocomplete, autocorrect, a length limit), and only a field left unchanged for 1 s, and still unchanged 300 ms after its UI thread answers a message, fails with `type_not_delivered` (a thread that does not answer within 2 s is not checked)). The pointer never moves. Shortcuts with modifiers need drive mode. | `uia.rs` (`plan_act`), `background.rs` (`verify_typed`), `winlist.rs` (`background_key_target`) |
| Act, drive | `SendInput`, every record tagged `EVENT_TAG` in `dwExtraInfo`; typed text goes one character per call with a 15 ms pause at every length (one burst lost and repeated characters in Windows 11 Notepad, and squeezing long lines down to 6 ms still corrupted 2,000-character runs, public #939); the brain refuses a Drive `type` line over 1,000 characters (about 15 s) and tells the model to split it; before each character after the first, a user key or button press, a scroll, lost hooks, a held modifier or another window in front stops the line and lets go of held keys; refused while the user holds left or right Shift, Ctrl, Alt or Win (keys the agent holds itself are left out); in Private mode every point and press must be on the target's window and keys go out only while it is in front; punctuation through `VkKeyScanExW` on the foreground layout | `keys.rs` (`drive`, `pace_typing`, `modifier_guard`, `require_on_target`) |
| Held keys and buttons | what the agent holds (`hold control`, `hold mouse`) is tracked and let go of on Esc twice, takeover, `release all`, a `SendInput` that Windows cuts short (including a character left half typed) and exit; `computer.input.nack` lists what was released | core `plan::Held`, `Input::release_all`; `keys.rs` |
| Esc twice, takeover | `WH_KEYBOARD_LL` and `WH_MOUSE_LL` on their own thread, never swallowing input; the session polls them between brain messages and before every command; if the hook loop fails (`GetMessageW` returns -1) the session stops as if Esc was pressed twice | `hooks.rs`, core `safety.rs`, `session.rs` (`poll_user`) |

Esc twice stops the session in every mode. Takeover (user input interrupting
the agent) applies while commands run or the agent holds a key or button,
and not in background or guide mode, as in the macOS app: the rest of the
batch never runs and held keys are let go.

Esc twice may not reach Freefall while a window running as administrator
has focus: Windows does not pass input meant for an elevated window to a
non-elevated process's hooks. Click a normal window first, or close the
terminal running `freefall-windows`. The client says so before the first frame.

Drive mode needs a consent UI the headless binary does not have, so
`freefall-windows` refuses `--mode drive` today (TODO in
`clients/core/src/runner.rs`). The drive fixes above are tested with fakes on
any OS and, on the Windows runner, by `tests/e2e_windows.rs`; none has run on
a real desktop yet.

The session sends `platform: "windows"` in `session.create`, so the brain plans
ctrl shortcuts (`cmd` is the Windows key there), the safety gate confirms
Shift+Delete and checks other combos for risk, and typed text goes through
the Windows shell deny rules.

Coordinates: the client is per-monitor DPI aware (v2), so global points are
physical pixels and every display reports scale 1. Full-screen capture uses
the primary monitor (display 1). At startup, `--private APP` picks the monitor
showing the largest part of the app's topmost visible window. It stays on
that monitor for the session. If you move the app to another monitor, start
a new session there.

## Tests

```
make test-windows      # every decision above, on any OS
make check-windows     # the real backends type-check for x86_64-pc-windows-msvc, warnings denied
make test-clients      # plus the real brain: tests/brain_platform.rs checks ctrl is planned for this client
```

`tests/e2e_windows.rs` runs on a real Windows desktop only (the
`windows-latest` CI job sets `FREEFALL_WINDOWS_E2E=1`): it starts the brain
with a scripted fake model and the fixture app (`src/bin/fixture.rs`: a Name
field, a Password field holding a known secret, a button), binds to the
fixture in Private mode, types into the field and presses the button through
UI Automation, and checks that the fixture saw the press, the secret never
appeared in any tree, every read and frame was the fixture's, a full-screen
frame is a JPEG of the primary display, and the hooks turn the user's Esc
twice into a stop while ignoring the agent's own tagged Esc.

## Windows CI coverage

The [CI workflow](../../.github/workflows/ci.yml) runs Clippy and the Rust
client tests on a Windows runner, then the desktop end-to-end tests against
the fixture app: capture, UI Automation and the hooks. The separate `msi` job
builds the installer, then installs, checks and removes it.

Try the release on your own setup and report differences, especially for
particular apps, Windows versions and display configurations.

## Packaging

`packaging/build-msi.ps1` builds `ARGUS-<version>-x64.msi` (released as
`ARGUS-windows-x64.msi`, WiX 5, pinned) with its own ARGUS `UpgradeCode`
(`{A595E7A6-B68A-423A-B4E9-E76CF119F7EA}`):
the release client (`argus-windows.exe`) and app (`argus-app.exe`) in `bin\`
(added to PATH), the python.org Windows embeddable Python in `brain\python\`
(version and SHA-256 pinned in the script), the brain and its dependencies next
to it, `argus-brain.cmd` to start it on loopback, and `argus.cmd`, the Start
menu entry. Only `bin\` goes on PATH, so `bin\argus.cmd` and
`bin\argus-brain.cmd` run the launchers one folder up: `argus`,
`argus-brain.cmd` (arguments pass through, e.g. `--port 8799`), and
`argus-windows` all work by name in a new terminal.

> **Migration from older Freefall-branded builds:** Earlier ARGUS builds
> reused upstream Freefall's `UpgradeCode`
> (`{8CE23E8A-4ACA-422D-93C7-FC73103F1D20}`), install folder, and
> `%APPDATA%\Freefall\app.txt` path, so they cannot be distinguished
> automatically from an upstream Freefall installation. ARGUS does not
> auto-uninstall Freefall. Uninstall any older Freefall-branded ARGUS build
> manually from Apps & Features, then install `ARGUS-windows-x64.msi`. Existing
> settings in `%APPDATA%\Freefall\app.txt` are left untouched and read as a
> fallback until `%APPDATA%\ARGUS\app.txt` is saved; API keys under
> `Freefall:<ENV>` must be re-entered under `ARGUS:<ENV>`.

- **Started by hand.** `freefall-windows` run from a terminal, without
  `--fake`, starts the bundled brain itself when nothing listens at `--brain`
  (public #1213: it used to stop at "connection refused"). It finds the brain
  one folder above its own `bin\` (`brain\python\python.exe`), runs it the
  way `freefall-brain.cmd` does on the `--brain` port, waits up to a minute
  for it to listen, prints its notes (a missing model key, for one), and
  stops it when the run ends; the brain also exits when the client's pipe to
  it closes. If the brain exits before it listens, never listens, or dies
  during the run, the error ends with the brain's own output, one `brain:`
  line each. `--fake` never starts one (it is the Start menu entry's check),
  and a client outside an install adds how to start a brain to "cannot reach
  the brain".

- **The brain proves it is ours.** A brain the client or the Start menu entry
  starts gets a fresh 32-byte owner token in `FREEFALL_OWNER_TOKEN` (the
  entry makes it with the bundled Python). Every client run sends a fresh
  nonce and HMAC-SHA256(token, "freefall owner app\n" + nonce) in
  `session.create` and needs HMAC-SHA256(token, "freefall owner brain\n" +
  nonce) back in `session.created`: the Mac app's handshake. Until then the
  client acts on nothing the brain sends (no command, element table or
  confirmation reply), and without it the run stops with "brain not
  verified" before any frame. The token never crosses the socket. If another
  program (not a Freefall brain) holds the asked port, the client starts its
  brain on the next free one, up to 10 ports on. A brain started by hand
  (`freefall-brain.cmd`, no token) is used as it is, and the run prints
  "brain not verified: this launch did not start the brain".

- **A second launch.** A brain started with a token serves only the
  Freefall that started it. A second Start menu launch, or
  `freefall-windows` in a terminal, while that brain runs is refused by
  it: the client says "another Freefall is running ... Close that Freefall
  first (on Windows, the "Freefall brain" window on the taskbar)" and exits
  3, and the Start menu entry prints "Freefall is already running" at once
  instead of waiting a minute for a second brain that cannot get the port.
  If the first launch's brain window was closed, `freefall-windows` starts
  its own brain with a fresh token.

- **Keys and hosted services.** The brain the client or the Start menu entry
  starts keeps the keys set in the shell (that is where the planner's key
  lives on Windows), but runs with `serve --only-named-hosted`: the safety
  check and speech-to-text use a hosted model only when you named one
  (`decider` / `stt` in the brain's config file, `FREEFALL_DECIDER` /
  `FREEFALL_STT`, or `--decider` / `--stt` to `freefall-brain.cmd`).
  Otherwise the safety check is the offline `local` checker and push to talk
  is off, even with `OPENAI_API_KEY` set, and the brain prints a `note:`
  saying so (public #1250). Every run then prints which hosted services the
  brain sends the screen, text or audio to, from its `session.created`, for
  example `hosted services the brain sends screen, text or audio to:
  Anthropic (planner)`. A self-hosted server is named when its
  `FREEFALL_<VENDOR>_BASE_URL` in this shell is not loopback; an
  OpenAI-compatible server without one is named as "set in the brain's
  config". `freefall-brain.cmd` run by hand does not add the flag.

- **What a user sees.** The installer shows the license, its progress and a
  last page that says where Freefall was installed and that it is in the
  Start menu (WiX's UI extension, pinned to the WiX version). The Start menu
  entry "Freefall" (all users) runs `freefall.cmd`. It first says that the
  Windows preview plans each task and shows what it would do, and does not
  click or type yet. It starts the brain in its own minimized window through
  `freefall-brain.cmd`, unless a brain already answers. It waits up to a
  minute for the connection check to pass (`freefall-windows --fake` with no
  task: fake backends, so the check installs no input hooks and captures no
  screen), then asks for tasks and runs each one with `freefall-windows` in
  dry-run. `cmd.exe` runs both launchers, so no new program ships for them;
  the build writes them with CRLF line ends. Apps and features lists Freefall
  with links to the project and its issues, and removes it.
- **Package check.** Before installing anything, the `msi` CI job and the
  release job run `scripts/ci/check_msi.py tables` on the built MSI. It reads
  the MSI's own database and fails unless it ships `freefall.cmd`, both
  `freefall-brain.cmd` copies, the client, the brain's `python.exe` and
  `LICENSE.txt`, the Start menu entry running `freefall.cmd`, the PATH entry,
  the setup pages and the upgrade code. The v0.2.0 MSI had no launchers, no
  Start menu entry and no setup pages (public #1440, #1462). The same script
  runs locally with msitools: `python3 scripts/ci/check_msi.py tables <msi>`.
- **No Visual C++ runtime needed.** The client links the C runtime in
  (`+crt-static`): a clean Windows has no Visual C++ runtime, and the
  v0.2.0 client needed `VCRUNTIME140.dll`. The CI runners have that runtime,
  so the build checks the client's imports (`check_msi.py imports`) instead.
- **Install check.** The `msi` CI job and the release job run
  `packaging/check-msi.ps1` on the runner after the build. It installs the
  MSI silently and checks the Apps and features entry (name, version,
  publisher, uninstall command), the Start menu entry and its target, the
  installed files, that the installed brain imports, and, with the PATH a
  new terminal gets, that `freefall-brain.cmd` and `freefall-windows` are
  found by name and the brain starts by name. Then it uninstalls
  and checks that the entry, the Start menu entry and the folder are gone.

- **Signed Python.** Windows Smart App Control, which runs only signed or
  reputable code, blocked the unsigned `_asyncio.pyd` and `_overlapped.pyd` of
  the earlier standalone CPython, so the brain could not start (public #810).
  python.org's embeddable Python is signed, and the build fails unless every
  `.exe`, `.dll` and `.pyd` in it has a valid signature from an exact,
  expected signer, matched by certificate thumbprint and common name: the
  Python Software Foundation for everything except `vcruntime140.dll` and
  `vcruntime140_1.dll`, which are Microsoft's: their own signature ("Microsoft
  Windows Software Compatibility Publisher"), or the Windows system catalog's
  ("Microsoft Windows"), which Windows can report instead because it ships the
  same DLLs. The SHA-256 pin on the archive fixes the files themselves. A
  failed check lists every file that did not match.
- **Hash-locked dependencies,** as the macOS DMG does: every dependency is an
  exact pin in `pyproject.toml` (with `pywin32`, mcp's Windows-only
  dependency, under a `sys_platform == 'win32'` marker), installed from
  `scripts/brain-lock-windows.txt` (`python3 scripts/dmg_brain.py lock`
  regenerates it with `uv pip compile --python-platform x86_64-pc-windows-msvc
  --generate-hashes`) with `--require-hashes --no-deps`, wheels only, from
  PyPI only, with `PIP_CONFIG_FILE` set to the null device and no `PIP_*`
  variable from the build machine. The build fails if the lock and the pins
  differ or if pip installed anything that is not an exact pin. The embeddable
  Python has no pip, so a host Python of the same minor version installs into
  its `Lib\site-packages` through a throwaway build venv, and the brain itself
  is built offline (`--no-build-isolation --no-index`) with the locked
  setuptools.
- **Only what the brain runs,** as the macOS DMG does (`PRUNE_SITE` in
  `scripts/dmg_brain.py`). setuptools is left out after the build: its
  unsigned launchers would ship, and its `distutils-precedence.pth` would run
  at every brain start. Of pywin32 only what mcp imports stays: `pywintypes`,
  `win32api`, `win32con` and `win32job` (with `_win32sysloader` and the
  pywintypes DLL). Pythonwin, COM, ISAPI, the service host, the demos, tests,
  headers and the other extension modules are left out. The build, and the
  install check on the installed copy, import these modules and fail if they
  do not load.
- **Still unsigned:** the client and the compiled parts of some dependency
  wheels (cffi, cryptography, msgpack, pillow, pydantic-core, pywin32,
  rpds-py, websockets). The build prints them; Smart App Control judges those
  by reputation.
- **Isolated brain:** `freefall-brain.cmd` runs `python.exe -I -B`, so user
  site-packages, `PYTHONPATH` and `PYTHONUSERBASE` cannot load code into it.
- **No build-machine paths:** the client is built with `--remap-path-prefix`
  for the checkout and the cargo home, pip installs with `--no-compile`,
  `direct_url.json` and the console-script launchers are removed, byte-code is
  compiled once with
  `python -B -m compileall -f -s <stage> -p brain\python --invalidation-mode unchecked-hash`,
  and the build fails if any staged file still names the checkout, the stage
  folder or the cargo home.

It builds a file; it does not sign, upload or publish. The `msi` CI job runs it
on every pull request, with Python 3.13 as the host.

```
pwsh clients/windows/packaging/build-msi.ps1 -HostPython python
```

For the optional Windows offline speech pack, local model setup and measured
voice diagnostics, see [Windows voice diagnostics](../../docs/windows-voice-diagnostics.md).

## Planned A.R.G.U.S. scope (not yet implemented)

The canonical engineering specification, hard guardrails, latency targets (`T0–T7`), and phase roadmap live in [docs/windows-roadmap.md](../../docs/windows-roadmap.md). Summary of planned phases for `freefall-app`:

- **Phase 2 (Reliability & Privacy):** Quiet startup to system tray + right-edge dot/cursor (no auto-opened Settings popup; `Ctrl+Shift+Space` active immediately), telemetry allowlist scrubbing, root-cause fix for the packaged `fake:demo` timeout, repaired `check-desktop.ps1`, and unified `< 200 ms` local Stop (`stop_request` + `Client::run_queue`).
- **Phase 3 (3-Tier Auto-Router & Live Voice):** Expanded Tier 1 `jarvis.rs` (dynamic app/file launching unified with `Client::open`, embedded math, media keys, screenshots), Tier 2 fast free APIs (NVIDIA NIM / Gemini Live streaming WASAPI audio), Tier 3 `agy` CLI with 3-minute warm keep-alive, and `--doctor` diagnostics.
- **Phases 4–5 (Targeting & Cursor):** Foreground window binding in `resolve_target`, local-first numbered UI Automation controls, newest-frame-only capture with password-manager masking, click-through (`WS_EX_TRANSPARENT`) spring cursor decoupled from `< 50 ms` execution, and 100%/125%/150% DPI verification.
- **Phase 6 (Right-Edge Dock & WebView2 Settings):** Right-edge idle dot → hover vertical pill → flyout cards + 5-tab Raycast/iOS instant-apply Settings UI (mockup approval required first), replacing Edge `--app` and 350 ms HTTP polling with `PostWebMessageAsJson`, tight HWND resizing, and `WDA_EXCLUDEFROMCAPTURE`.
- **Phases 7–8 (MSI, Signing, MCP & PDF Companion):** Clean MSI install & optional secret-gated Authenticode signing; Python MCP Client (`modelcontextprotocol/python-sdk`) for GitHub (read-only), Google Calendar and Gmail; PyMuPDF underline/highlight PDF Study Companion with right-edge Markdown notes drawer (reviewing AGPL-3.0 licensing before public bundling); and A.R.G.U.S. persona/wake-word polish.
