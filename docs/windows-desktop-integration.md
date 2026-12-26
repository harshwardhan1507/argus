# Windows desktop integration

See the [A.R.G.U.S. Windows Master Engineering Blueprint & Roadmap](windows-roadmap.md) for the canonical planned scope (Phases 1–8), 3-tier auto-router, right-edge WebView2 dock & 5-tab Settings UI, MCP Client connectors, PDF Study Companion, safety/privacy rules, and latency measurement contract.

> **Repository note:** `harshwardhan1507/argus` (`main`) continues from the Phase 1 merge of native Windows desktop integration (upstream PR #930 / checkpoint `67ae321`) with upstream `walidboulanouar/freefall` v0.3.1 (`3d37d8b`). It preserves that proposal's authorship and the existing Windows capture, UI Automation, private-target, frame-mapping and input backends. It is a development build, not an official released installer of upstream Freefall.

The desktop app has an ask window, mode selector, model/key setup, private
app selection, task history, action confirmation cards, a tray icon,
companion and Guide drawings. Windows SAPI speaks replies locally when
Speak replies is enabled. Ctrl+Space starts voice capture. Pause to end an utterance, tap the shortcut again, or hold it and release to submit.

Integration changes:

- A brain the app starts receives a fresh owner token in its environment.
  Each session uses a new nonce and the current protocol's two HMAC-SHA256
  proofs. The token itself is not put on the socket, in arguments, in files
  or in logs. No frame or task is sent until the brain's proof is verified.
  Commands arriving before identification are rejected.
- The native app transcribes on the computer. With the bundled MSI brain,
  Windows System.Speech receives a bounded WAV over stdin and returns text.
  With a source brain, the app prefers a downloaded Freefall speech model
  when the `local-stt` runtime is available. The text of a request and the
  selected capture scope go to the planner provider after disclosure is accepted.
- Existing MSI launcher PATH fixes and current input safety fixes are kept.

`windows-speech` needs Windows .NET Framework System.Speech and its installed
en-US recognizer. It does not install language packs or alter microphone
permissions. Unsupported languages fail with a setup message. The helper is
compiled from the packaged C# source using Windows' .NET Framework compiler
into the current user's local application data. No additional Python or
Rust package is needed for speech recognition.

Build `argus-app` from `clients/windows` with the repository's pinned Rust
toolchain and Windows MSVC/SDK tools. A source build uses `FREEFALL_PYTHON`
to choose a Python environment with this branch installed. An MSI build
(`ARGUS-<version>-x64.msi`, released as `ARGUS-windows-x64.msi`) stages the
app with its own brain under `C:\Program Files\ARGUS` using ARGUS's own
`UpgradeCode` (`{A595E7A6-B68A-423A-B4E9-E76CF119F7EA}`). Because older
ARGUS builds shared upstream Freefall's `UpgradeCode` and install folder, they
cannot be distinguished from upstream Freefall installs automatically: uninstall
older Freefall-branded ARGUS builds manually before installing ARGUS. Existing
`%APPDATA%\Freefall\app.txt` settings are read non-destructively as a fallback
until `%APPDATA%\ARGUS\app.txt` is saved; Credential Manager keys under
`Freefall:<ENV>` must be re-entered under `ARGUS:<ENV>`.

## Local speech model

In the Python 3.12 or 3.13 environment used for a source build, install the
optional runtime and download Parakeet before starting the app. The app
detects installed models when it starts speech recognition. The Windows recognizer is
available by default with the MSI and requires an installed English recognizer.

```powershell
python -m pip install '.[local-stt]'
python -m freefall speech-model install parakeet:v3
```

Remaining compatibility limits must stay visible: this does not implement
the Windows ChatGPT-plan ownership check, the Mac update system or all of
the Mac's Live/realtime UI. Real microphone, UIA targeting, DPI, task stop,
speech and installation checks must be completed on the destination PC
before this development build is treated as ready for everyday use.

## Current code paths and known planned changes

- `clients/windows/src/win/app.rs` currently owns lifecycle, tray, hotkeys,
  workers, rendering, settings, routing and cancellation; Phase 2 covers quiet
  startup (no auto-opened Settings popup, `Ctrl+Shift+Space` active immediately)
  and unifying `stop_request` with `Client::run_queue` (`< 200 ms` Stop without
  the 250 ms `TIMER_WATCHDOG`). Phase 4 fixes `resolve_target` ignoring the
  remembered foreground window. Phase 6 begins modularizing this file.
- `clients/windows/src/fsm.rs` uses request IDs to reject stale updates and
  records stage durations. Treat `%LOCALAPPDATA%\Freefall\telemetry.jsonl`
  and `GET /api/telemetry` as sensitive. They may contain user requests or
  replies. Do not upload them. Phase 2 replaces free-form logging with a
  strict allowlist scrubbed at write time.
- `clients/windows/src/jarvis.rs` recognizes simple commands such as
  `open notepad` and `open spotify` locally (`launch` via `ShellExecuteW`).
  Phase 3 expands this into Tier 1 of the 3-tier auto-router (dynamic Windows
  app/file launcher, math, media keys, screenshots) unified with `Client::open`
  in `clients/core/src/session.rs`.
- `clients/windows/src/settings_ui.rs` currently serves a local HTTP page in
  Microsoft Edge `--app` mode with 350 ms polling. Phase 6 replaces it with
  embedded transparent WebView2 (right-edge idle dot, hover vertical pill,
  flyout cards, 5-tab instant-apply Settings UI) using `PostWebMessageAsJson`
  and `WDA_EXCLUDEFROMCAPTURE`.
- `clients/windows/src/win/ground.rs` uses window bounds and UI Automation
  to look for a visible result. `clients/windows/src/motion.rs` defines
  the current Bézier animation for the cursor; Phase 5 drives it strictly from
  verified UIA targets with click-through (`WS_EX_TRANSPARENT`) rendering and
  numbered control badges.
- The microphone path feeds voice activity detection, the waveform and the
  local speech worker. See [voice diagnostics](windows-voice-diagnostics.md)
  for earlier experiments, hardware measurements, and Phase 3 streaming plans.
- Planned Phase 8 additions (not yet implemented): Python MCP Client manager
  (`modelcontextprotocol/python-sdk`) for GitHub (read-only), Google Calendar
  and Gmail, and a PyMuPDF-based PDF Study & Markdown Notes Companion. See
  [windows-roadmap.md](windows-roadmap.md).
