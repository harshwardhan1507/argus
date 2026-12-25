# Windows voice and screen agent roadmap

**Status** — Phases 2–7 are planned. Each phase needs approval before work starts.
The baseline is the Phase 1 merge of Windows checkpoint `67ae321` and upstream
v0.3.1 at `3d37d8b`. File references use symbols so they survive line changes.

**Privacy warning for this baseline** — Keep real password managers closed and
use synthetic data for screen tests. After the pinned merge, upstream
[`98c9b94`](https://github.com/walidboulanouar/freefall/commit/98c9b94ebe03bff926fb18f60092273ea39835f6)
corrected how Private mode masks a target vault when another app covers it.
Private capture omits the covering app, so the visible desktop alone cannot
determine which pixels to hide. Review that fix separately before using real
data. This roadmap does not change the pinned code.

## Design rules

- Keep the Windows client native Rust. Use Win32 for windows and input, WASAPI
  for audio, Windows Graphics Capture for pixels and UI Automation (UIA) for
  controls. Rust owns cancellation, timing and local actions. Reuse the existing
  Python provider sessions. Embed WebView2 only for settings. No Electron.
- Show listening, thinking, waiting for approval, acting and stopped states
  immediately. Keep the current target and sharing scope visible. Keep a local
  Stop control and keyboard shortcut available even when the network stalls.
- Require a fresh, explicit yes before sending, deleting, purchasing or handling
  credentials. Expiry, dismissal, lost focus on the target, cancellation and
  missing confirmation UI must fail safely. Keep upstream password-manager
  masking, secure-field checks, frame validation and mandatory confirmations.
  Use harmless fixtures for risky actions.
- Start with offline fixtures. Ask before any paid API call. Obtain disclosure
  consent before transmitting audio or screen content. Keep secrets, user text,
  screenshots and raw recordings out of diagnostics and CI artifacts.

## Phase 2 — Make the packaged demo diagnosable and Stop reliable

**Why** — A stale test can time out even when the app progresses. A status change
alone cannot prove that work stopped. Current telemetry can include a request's
words, so it is unsafe to upload raw logs.

1. **Protect diagnostics first.** In [win/app.rs](../clients/windows/src/win/app.rs)
   (`append_telemetry`, `diagnostic_event`, `append_log`) and
   [fsm.rs](../clients/windows/src/fsm.rs) (`to_json`), replace free-form logging
   with an allowlist of request IDs, stage names, elapsed times, outcome codes
   and safe counters. Scrub the file at
   `%LOCALAPPDATA%\Freefall\telemetry.jsonl` at write time and protect exports,
   status endpoints and test failure output. Keep partial/final transcripts,
   commands, replies, error text, titles, prompts and keys out. Never collect
   historical logs. Test with distinctive dummy strings and block upload on a leak.
2. **Find the first failing stage.** Use a fresh Windows runner and the installed
   Start menu shortcut, isolated settings, `fake:demo`, Dry-run and no keys.
   Trace launch, settings, brain spawn and exit, readiness, connection, owner
   handshake, recipient disclosure and answer, first capture, submission, first
   reply and terminal task event in their observed order. Include safe stage
   timings on success and failure. Compare the packaged run with a source run.
   Separate a missing test observation from a stalled process or lost event.
   Reproduce the break, correct its cause and keep the existing time budget.
3. **Repair the smoke test.** [check-desktop.ps1](../clients/windows/packaging/check-desktop.ps1)
   looks for old dialog IDs (101, 105, 102) and the literal `Stopped`. The UI
   also uses `Interrupted` for cancellation. Drive the actual UI by stable
   accessible controls, verify state and request ID, and assert completion,
   cancellation of a second task and success of a third. Do not dump history.
   Only upload newly generated, validated stage records, including on failure.
4. **Cancel locally.** Link `stop_request` and the request flag in `win/app.rs`
   with [session.rs](../clients/core/src/session.rs) (`Client::run_queue`).
   Wake the worker directly on Stop, local spoken Stop or double Esc. Remove the
   250 ms watchdog dependency for Esc. The UI button already posts a message
   and the active worker pumps at 50 ms. Interrupt waits, reject pending
   approvals, invalidate stale replies, clear queued actions and speech, release
   held input and check cancellation immediately before each side effect.

**Acceptance** — Repeated cold and warm installations complete the no-key demo
without extending timeouts. No dummy secrets or text appear in the log, console
or artifacts. Test Stop during startup, a stalled connection, a wait, an approval,
speech and a multi-action batch. Verify no later action fires and a new request
works. Measure from local Stop input to cancellation and release in **under
200 ms**. Record spoken detection delay separately, including the time from
the last voiced sample. Report misses even when the UI updates immediately.

## Phase 3 — Stream live voice and share one app launcher

**Why** — Waiting for 550 ms of silence and a complete local transcript uses
more than the entire simple-command budget before a provider can act.

- In [win/voice.rs](../clients/windows/src/win/voice.rs) and
  [win/streaming.rs](../clients/windows/src/win/streaming.rs), stream bounded
  PCM chunks from WASAPI through the authenticated session while the user
  speaks. Keep offline recognition and local Stop available. Show the selected
  provider and mic state. Never queue stale speech after a reconnect.
- Reuse the persistent [Gemini](../src/freefall/live/gemini.py) and
  [OpenAI](../src/freefall/live/openai.py) adapters. In `Client::pump`, decode
  incoming binary reply audio, validate format and sequence, and play through
  the native output path. Interrupt playback on Stop or when the user speaks
  again. Do not block the command queue on audio.
- Expose only `open_app` in the prototype. Route
  [jarvis.rs](../clients/windows/src/jarvis.rs) (`launch`) and `Client::open`
  through one Rust executor with the same validation, allowlist, mode, consent,
  cancellation and result checks. Verify the intended window actually opened.
  Deduplicate repeated tool calls. Do not accept arbitrary shell commands.

**Acceptance** — Prove sequential turns reuse one session. Exercise missing
audio, reconnect, duplicate calls, cancellation and a rejected target offline.
With separate approval, compare Gemini and OpenAI on the same human commands,
device and network. Record warm and cold results using the following markers.

### How to measure latency

Use a monotonic Rust clock and a request ID. Record events as they happen.
Streaming events may arrive out of order. Mark absent stages as unavailable.
Do not subtract timestamps from different machines.

| Marker | Observation |
| --- | --- |
| T0 | Last voiced input sample, or submit time for a typed command |
| T1 | End of turn detected |
| T2 | Final transcript available, if the route produces one |
| T3 | Complete tool request received or local intent resolved |
| T4 | Validation and any required human approval complete |
| T5 | OS action dispatched, including actual click dispatch |
| T6 | Expected result observed in the target app |
| T7 | First reply audio submitted to WASAPI. Check audibility separately. |

Report sample count, median, P95, failures per attempt and cancellations by
route, provider and cold/warm state. Record T5 − T0 for simple local commands
(**under 500 ms**) and speech end to cloud action (**about 1 s**). Record
T5 − T3 for tool to click (**under 50 ms** on already-authorized actions).
Report approval wait separately and retain end-to-end time. Never skip safety
checks to meet a budget. Track T6 separately to catch launches that silently fail.

## Phase 4 — Bind the right window and number its controls

**Why** — `resolve_target` in `win/app.rs` ignores the remembered foreground
window. An empty Private target currently returns no binding. Full-screen
capture must never be an implicit recovery path for restricted modes.

- Resolve the explicit app or last eligible foreground window before Freefall
  takes focus. Verify the process identity, creation time and window again
  before capture or action. Pause and ask for a target if it disappears,
  changes identity or is ambiguous. Keep capture within the approved scope.
- Inspect the bound window locally through [win/ax.rs](../clients/windows/src/win/ax.rs)
  first. Extend the existing element table with numbered, actionable controls.
  Associate each ID with its target and snapshot. Share only the minimal safe
  role and label when needed. Never expose protected values or descendants.
- Use ID-based UIA actions before coordinates. Revalidate each ID and refuse
  expired or changed controls. Only when pixels are needed and allowed, consume
  the newest frame from [win/capture.rs](../clients/windows/src/win/capture.rs).
  Drop stale frames, mask password managers before encoding and avoid a backlog.

**Acceptance** — Test two similar windows, focus changes, resizing, closure,
process restart, protected fields, an intervening password manager and an expired
ID. Cover a dummy vault with an unrelated app, capture the bound target locally
and verify the masked area stays black before and after moving the covering
window. Verify the correct control acts, rejected requests send no wider frame
and UIA-only requests transmit no pixels. Confirm the result locally.

## Phase 5 — Make the cursor and badges click-through

**Why** — The main arrow currently handles mouse clicks. It can intercept the
click meant for the application below it.

- In `win/app.rs`, make the layered main arrow and numbered badges transparent
  to input without taking focus. Keep Talk and Stop accessible in separate
  controls and by keyboard. Keep confirmation cards interactive.
- In [motion.rs](../clients/windows/src/motion.rs), animate a spring on a
  separate rendering schedule. Retarget smoothly, offer reduced motion and
  never wait for animation to finish before dispatching an authorized action.
- Anchor badges to the same snapshot and physical coordinates as the UIA table.
  Handle monitor offsets, per-monitor DPI and label collisions. Clear badges on
  cancellation or snapshot changes. Keep overlays out of shared frames.

**Acceptance** — Click, scroll and drag through the arrow and badges at **100%,
125% and 150%** scaling and across mixed-DPI displays. Check alignment, focus,
legibility and retargeting. Compare T5 − T3 with motion enabled and disabled.

## Phase 6 — Embed settings in a native window

**First deliverable** — Show a mockup and wait for approval before coding.

| Page | Controls to show in the mockup |
| --- | --- |
| General | Startup, tray, keyboard shortcuts and reduced motion |
| Voice | Input and output devices, live level, talk modes, playback and interruption |
| Model | Local or hosted provider, model, connection status and cost disclosure |
| Privacy | Current target, sharing scope, approval rules and diagnostics |

Replace the separate Edge app and 350 ms HTTP polling in
[settings_ui.rs](../clients/windows/src/settings_ui.rs) with embedded WebView2
hosted by Rust. Load bundled content, validate messages and publish state changes
as events. Keep sensitive values out of page state. Preserve existing preferences,
keyboard navigation, accessible labels and a visible Stop control.

**Acceptance** — Check that repeated opening reuses one window, changes persist,
offline and missing-runtime errors are understandable, and events reach the UI
without a polling loop. Confirm settings never obstruct Stop or approval.

## Phase 7 — Verify an installable MSI and prepare signing

Use [build-msi.ps1](../clients/windows/packaging/build-msi.ps1),
[check-msi.ps1](../clients/windows/packaging/check-msi.ps1) and the Windows job
in [release.yml](../.github/workflows/release.yml). Plan optional Authenticode
signing for the project executables before packaging and the MSI afterwards.
Timestamp and verify signatures. Keep credentials in the protected release
environment. Label unsigned development builds, and fail on partial signing
configuration or failed verification. Obtain approval before credential use.
A signature identifies the publisher. Check [SmartScreen reputation](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation)
on a clean system because new signed files can still trigger warnings.

**Acceptance checklist to deliver with the tested build**

- On clean Windows without developer tools, record the installer hash, version,
  signature and prompts. Verify install, both Start menu shortcuts, PATH,
  bundled brain, settings, offline demo, Stop and a fresh request.
- Check upgrade, uninstall and reinstall, including shortcut and PATH cleanup.
  Keep personal data separate from disposable test profiles.
- On a real user's hardware, check permission denial and recovery, a human
  saying “Open Notepad”, the recognized text or live intent, one verified window
  and audible playback. Interrupt a reply and cancel a queued second action.
  Test rejection of a simulated sensitive action and inspect redacted logs.
- Report every item as passed, failed or unverified with its environment and
  timings. A compiled binary, fixture or synthesized voice alone cannot establish
  human microphone, screen, cursor, speaker or latency acceptance.

## Windows workflow coverage

[ci.yml](../.github/workflows/ci.yml) supports manual runs on a selected branch,
pull requests and pushes to `main`. Its Windows jobs cover Python, Rust, desktop
fixtures and an MSI install/uninstall. The general MSI job omits `-CheckDesktop`.

[windows-desktop-build.yml](../.github/workflows/windows-desktop-build.yml)
includes the packaged `-CheckDesktop` test. Its push filter currently selects only
`windows/native-desktop-integration`. In a later approved workflow change, add
explicitly chosen integration branches or a pull request trigger. Keep manual
dispatch and ensure the workflow also exists on the fork's default branch,
as required by [GitHub's manual run rules](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow).
Validate the chosen trigger and commit SHA on Windows. Branch filters cannot
restore a disabled Actions service.
