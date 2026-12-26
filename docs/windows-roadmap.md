# A.R.G.U.S. — Windows Master Engineering Blueprint & Roadmap

**Project:** **A.R.G.U.S.** (*Autonomous Reasoning and General Utility System*) — Native Windows Voice + Screen AI Assistant  
**Repository:** [`harshwardhan1507/argus`](https://github.com/harshwardhan1507/argus) (Public standalone repository, default branch `main`)  
**Upstream Reference:** [`walidboulanouar/freefall`](https://github.com/walidboulanouar/freefall) (MIT License; read-only `upstream` remote, pinned baseline `v0.3.1` / `3d37d8b`)  
**Local Workspace:** `D:\Programming\ARGUS` (Microsoft Windows build 26300)  
**Legacy Backup Fork:** `harshwardhan1507/freefall` (`D:\Programming\Freefall-Windows`, Draft PR `#1310` — kept untouched as backup)  
**Target Hardware:** Intel Core i5 / Core Ultra 5, Intel Arc integrated graphics (iGPU), 16 GB RAM  
**Timeline:** 1-Month (4-Week) Sprint  
**Status:** **Phases 0–5 merged on `main`. Phase 6 (dock geometry, Isle UI assets, and Win32 host helpers) implemented and reviewed in PR pending merge; WebView2 runtime embedding & `win/app.rs` modularization remain next.** Each phase requires explicit user approval before implementation begins.

**Last Updated:** December 26, 2026

See the [Windows progress log](windows-progress.md) for merge dates, PRs, and verification results.

> **Canonical Specification Notice:** This document is the single source of truth for A.R.G.U.S.'s planned feature scope, architecture, guardrails, and phase roadmap. Symbol names are used instead of brittle line numbers so references remain valid across git branches and upstream merges. For the visual Obsidian-linked knowledge vault, open [`docs/argus-vault/`](argus-vault/00%20-%20Home%20(MOC).md).

> **Privacy Warning for This Baseline:** Keep real password managers closed and use synthetic data for screen tests. After the pinned `3d37d8b` merge, upstream [`98c9b94`](https://github.com/walidboulanouar/freefall/commit/98c9b94ebe03bff926fb18f60092273ea39835f6) corrected how Private mode masks a target vault when another app covers it. Private capture omits the covering app, so the visible desktop alone cannot determine which pixels to hide. Review that fix separately before using real data.

---

## 1. Executive Vision, Identity & Core Decisions

A.R.G.U.S. is a low-latency, \$0-cost-friendly native Windows voice and screen AI assistant modeled after a calm, concise, high-competence technical butler (JARVIS-inspired):
* **Wake word & trigger target:** Transition from legacy `"Hey JARVIS"` wake word to **`"Hey Argus"`** / **`"Argus"`** (evaluating false-positive rate on real hardware), paired with instant global hotkey **`Ctrl+Shift+Space`**.
* **Signature interactions:** Morning briefing (*"Argus, good morning."*), project status check (*"Argus, what's the status of my projects?"*), and concise action confirmation (*"Certainly, sir."*).
* **Core stack:** **100% native Rust** on Windows (`windows` crate, WASAPI, Direct3D 11 Windows Graphics Capture, Microsoft UI Automation, and `SendInput`) paired with Freefall's shared `clients/core` and Python AI brain.

### Why Native Rust Over Electron or Local Ollama
* **Opensky (`saadkamal/opensky`):** Strong ready-made Windows consumer app (signed Electron `.exe`, numbered controls, Gemini Live / OpenAI Realtime), but carries Electron browser memory and IPC overhead. **Decision:** Adopt Opensky's best UX patterns (local-first active-window checks, numbered UI Automation controls, clean approval gates, signed MSI readiness) natively in Rust.
* **DeskDive (`lymvista/deskdive`):** Lightweight Rust binary with click-through HUD excluded from capture and instant takeover deadband. **Decision:** Borrow its native Windows HUD and capture-exclusion patterns.
* **Local Ollama (e.g., `qwen2.5vl:3b`):** Ruled out for the main vision/brain loop on an Intel i5 + Intel Arc iGPU + 16 GB shared RAM laptop (frequent CPU fallback and high RAM pressure alongside Chrome, Windows, and local STT). Keep local compute strictly to lightweight audio (Zipformer STT) and instant Rust commands.
* **MCP-Only Host Mode (`freefall mcp` inside Antigravity):** Ruled out as the primary UX because it forces the user to talk to Antigravity instead of pressing `Ctrl+Shift+Space` with A.R.G.U.S.'s own floating UI. Instead, **A.R.G.U.S. acts as an MCP Client** connecting to external services (GitHub, Google Calendar, Gmail).

---

## 2. Hard Guardrails & Operating Rules (Non-Negotiable)

1. **Strict Phase Gates:** Execute one phase at a time. Never start the next phase without explicit user approval.
2. **Git Safety:**
   * NEVER force-push.
   * NEVER delete branches.
   * NEVER push to `upstream` (configured with `no_push`), and NEVER modify `harshwardhan1507/freefall`, `windows/native-desktop-integration`, or Draft PR `#1310`.
   * Perform new phase work on dedicated branches off `main` (e.g., `phase2/reliability-stop-privacy`).
3. **Local Machine & Hardware Boundary:**
   * Even when an AI coding agent runs locally in `D:\Programming\ARGUS`, it must NEVER move the mouse, send keyboard/mouse input, record from the microphone, play audio, or capture personal windows without explicit permission for that specific test.
   * Run headless builds/unit tests locally (`cargo check`, `cargo test`, `pytest`), and use **GitHub Actions Windows runners** for clean-room builds and packaged MSI/UI smoke tests.
   * Never claim mic, audio, cursor, DPI, or live UI behavior "works" unless actually verified on real hardware. Mark hardware-dependent checks as **UNVERIFIED** and provide manual test steps.
4. **Privacy & Secrets:**
   * NEVER commit API keys, tokens, OAuth credentials, or personal data.
   * NEVER log secrets, raw spoken transcripts, or typed text in local telemetry or CI artifacts.
5. **Paid APIs:**
   * Always ask explicit permission before calling any paid API. Default to \$0 free tiers, offline/local Rust execution, or `fake:demo` for automated tests.
6. **Code-Enforced Safety Contract:**
   * Always confirm before **send, delete, purchase, login, or credential/password-field** actions (enforced in local code, never left solely to the LLM).
   * Expiry, dismissal, lost focus on the target, cancellation, and missing confirmation UI must fail safely.
   * **"Stop" is local** and must cancel all queued actions immediately (**< 200 ms**) without waiting for the cloud.
7. **After-Phase Reporting Format:**
   * For every step/phase, explain in plain language: (1) What was done, (2) Why, (3) Files affected, (4) What happened (test/CI results), and (5) What the user must test or approve next.

---

## 3. Verified Baseline & Audit Findings

### 3.1 Repository & Branch State
* **Standalone transfer baseline:** Branched from verified `phase1/windows-upstream` commit `7f4b77f` (which merges `upstream/main` `3d37d8b` / v0.3.1 onto Windows checkpoint `67ae321` in `ff49a7c`, adds formatting and roadmap docs, and documents the post-pin `98c9b94` private-capture note).
* **Active repo:** `https://github.com/harshwardhan1507/argus` (`origin`, default branch `main`).
* **Upstream reference:** `https://github.com/walidboulanouar/freefall.git` (`upstream`, push disabled via `no_push`).
* **Upstream v0.3.0–v0.3.1 Fixes Preserved During Merge:**
  * Password-manager window blackout in Windows screen captures (1Password, Bitwarden, KeePassXC, KeePass, Dashlane, LastPass, Proton Pass, Credential Manager).
  * Windows password-field detection and mandatory confirmation before typing.
  * Windows shell & PowerShell obfuscation blocking (`cmd` carets, PowerShell backticks, `%COMSPEC%`, `$env:ComSpec`, `-EncodedCommand` variants).
  * Non-bypassable confirmations (logins, payments, signatures, second message in same task, Return in focused chat field, `Alt+F4`/`Ctrl+W`/`Ctrl+Q`/`Ctrl+F4`).
  * Consent-before-first-frame, no typed text in logs, loop guards, Hinglish safety triggers (`"bhej do"`, `"mita do"`, `"kharid lo"`, `"bhugtan karo"`), and clear brain error propagation.

### 3.2 Current Architecture (Before Phases 2–8)
* **Layer A — Native Windows Rust Client (`clients/windows/src/`):**
  * [win/app.rs](../clients/windows/src/win/app.rs) (monolithic coordination file; handles lifecycle, tray, hotkeys, workers, rendering, settings, routing, cancellation — target for modularization in Phase 6).
  * [win/capture.rs](../clients/windows/src/win/capture.rs) (Windows Graphics Capture + D3D11 + JPEG; already drains queued frames via `TryGetNextFrame` to keep the newest frame).
  * [win/ax.rs](../clients/windows/src/win/ax.rs) (Microsoft UI Automation: `InvokePattern`, `ValuePattern`, `TogglePattern`).
  * [win/input.rs](../clients/windows/src/win/input.rs) (Win32 messages for background input, `SendInput` for foreground).
  * [win/monitor.rs](../clients/windows/src/win/monitor.rs) (Physical input monitoring and Double-Escape emergency interruption).
  * [jarvis.rs](../clients/windows/src/jarvis.rs) (Local simple command router; `launch` uses `ShellExecuteW`).
  * [fsm.rs](../clients/windows/src/fsm.rs) (Request states, timeouts, timing records, `to_json`).
  * [motion.rs](../clients/windows/src/motion.rs) (Cubic Bézier cursor animation, velocity continuity, reduced motion).
  * [settings_ui.rs](../clients/windows/src/settings_ui.rs) (Single Rust file with local HTTP server + embedded HTML/CSS/JS launched in Microsoft Edge `--app` mode, polling state with `setInterval(poll, 350)`).
  * Voice modules: [win/voice.rs](../clients/windows/src/win/voice.rs) (WASAPI 24 kHz mono PCM16), [win/streaming.rs](../clients/windows/src/win/streaming.rs), [win/speaker.rs](../clients/windows/src/win/speaker.rs) (Kokoro 82M / Windows SAPI), [win/sherpa/mod.rs](../clients/windows/src/win/sherpa/mod.rs) (Zipformer English, Nemotron 3.5 Streaming 600M multilingual, Hey JARVIS wake word).
* **Layer B — Shared Rust Core (`clients/core/src/`):**
  * [session.rs](../clients/core/src/session.rs) & [transport.rs](../clients/core/src/transport.rs): Local WebSocket (`ws://127.0.0.1:8765/v1/session`), session management, mutual HMAC owner auth, command queue (`Client::run_queue`), screenshot encoding, coordinate mapping, confirmation requests.
* **Layer C — Python AI Brain (`src/freefall/`):**
  * [server/session.py](../src/freefall/server/session.py), [server/dispatch.py](../src/freefall/server/dispatch.py), [safety/gate.py](../src/freefall/safety/gate.py).
  * [providers/agy.py](../src/freefall/providers/agy.py) (Persistent Antigravity CLI subprocess via newline-delimited JSON; historical warm follow-up ~2.9 s).
  * [live/agent.py](../src/freefall/live/agent.py), [live/gemini.py](../src/freefall/live/gemini.py) (Gemini Live), [live/openai.py](../src/freefall/live/openai.py) (OpenAI Realtime) — already implemented in Python, not yet wired to the Windows desktop audio stream.

### 3.3 Critical Bugs Found in Audit & Real-Machine Testing
1. **Startup UX Bug (Real-Machine Test):** Launching currently auto-opens the Edge `--app` Settings window. **Required:** Start silently into the system tray + floating right-edge dot + cursor only; `Ctrl+Shift+Space` activates/toggles immediately; Settings opens only on explicit user click.
2. **Hardcoded App Launching (Real-Machine Test):** `"Open Spotify"` and `"Open Notepad"` work locally in `jarvis.rs`, but `"Open Zed"` or `"Open File Explorer"` fall through to AI "thinking" and stall. Meanwhile, `Client::open` in `clients/core/src/session.rs` lacks a unified Windows executor with `jarvis::launch`.
3. **Broken AI Brain Round-Trip (Real-Machine Test):** Even `"2 + 2"` and `"Write 1, 2, 3 in Notepad"` get stuck in "thinking", time out, or get interrupted because `agy:default` stalls/hangs without surfacing `stderr` and Background targeting fails.
4. **Background Targeting Mismatch (`win/app.rs` `resolve_target` / `win/input.rs`):** `resolve_target` ignores the `_front` foreground-window argument when Private App is empty, causing `win/input.rs` to return `no_target_app` and creating a privacy risk if full-screen capture were used as an implicit fallback.
5. **Predefined Corner Cursor Sweep (Real-Machine Test):** The cursor moves upward in a fixed right-to-left top-corner path instead of moving to real UI targets.
6. **Emergency Stop Gap (`win/app.rs` `stop_request` / `TIMER_WATCHDOG` vs `session.rs` `Client::run_queue`):** UI cancellation watchdog uses a 250 ms timer (exceeding the `< 200 ms` target), and the UI cancellation flag is not unified with the shared Rust command queue.
7. **Voice Latency Bottleneck (`win/app.rs` / `session.rs` `Client::pump`):** Default 550 ms trailing silence threshold alone exceeds the `< 500 ms` simple command budget; AI waits for final local transcript instead of streaming audio; `Client::pump` drops incoming `Incoming::Binary(_)` audio frames.
8. **Telemetry Privacy Leak (`win/app.rs` `append_telemetry`, `diagnostic_event`, `append_log`; `fsm.rs` `to_json`):** `%LOCALAPPDATA%\Freefall\telemetry.jsonl` still writes full commands/spoken transcripts and reply text in completed records. Must be scrubbed at write time before uploading any CI artifacts.
9. **Packaged Demo Timeout & Outdated Smoke Test ([check-desktop.ps1](../clients/windows/packaging/check-desktop.ps1)):** Packaged `fake:demo` timed out after disclosure acceptance; additionally, `check-desktop.ps1` still targets legacy Win32 dialog IDs (`101–106`) and literal status `"Stopped"` instead of `"Interrupted"`.

---

## 4. Target Architecture: 3-Tier Auto-Router & Isle-Style CLI Lifecycle

Never use an LLM to decide which LLM to call. Route every request in **< 1 ms** using deterministic rules + automatic escalation, enforcing **one shared action contract** across all tiers (`click(element_id)`, `type(text)`, `press_key(keys)`, `open_app(name)`, `speak(text)`, `show_card(payload)`).

| Tier | Engine | Latency Target | Cost | Responsibilities |
| :--- | :--- | :--- | :--- | :--- |
| **Tier 1: Instant Local Rust** | `jarvis.rs` + `win/ax.rs` + `SendInput` | **< 20–100 ms** (voice < 500 ms) | **\$0** | Math (`fend-core` or `evalexpr`), media keys (`VK_MEDIA_PLAY_PAUSE`, `NEXT_TRACK`, `STOP`), screenshots (`win/capture.rs`), dynamic Windows app/file launching (Start Menu `.lnk`, App Paths registry, `PATH`, `explorer.exe`, `zed`), direct dictation, and instant **Stop**. |
| **Tier 2: Fast Free API** | **NVIDIA NIM** (`integrate.api.nvidia.com/v1`) and/or **Google AI Studio Free Tier** (`gemini-live-1`; `gemini-live-duplex-1` opt-in due to free-tier daily cap) | **~0.5–1.5 s** | **\$0** | Quick Q&A (`"2 + 2"`), writing into Notepad, single-app browser/YouTube control (*"open Chrome tab, find video, play, seek to 1:30"*), numbered UIA control clicks, and structured MCP summaries (Calendar/Gmail/GitHub). Verify exact active model IDs during Phase 3. |
| **Tier 3: Heavy CLI Runner** | Background **`agy` CLI** (optional auto-discovered Claude Code / Codex) with `--effort low/medium`, `--input-format stream-json --output-format stream-json`, `--json-schema`, `--print-timeout` | **~2–6+ s** | **\$0** *(optional consumer CLI plan at user's discretion)* | Complex multi-app workflows, *"Open Paint and draw something"*, deep code/file analysis, or automatic fallback escalation if Tier 2 stalls after 2 attempts. |

### Isle-Inspired CLI & Diagnostics Best Practices (from `zickrian/isle`)
* **3-Minute Warm Keep-Alive:** Keep the `agy` subprocess warm during active work and for **3 minutes afterward** for instant follow-ups; after 3 minutes idle, shut it down cleanly to **0% CPU** and free RAM.
* **Auto-Discovery:** Locate CLI binaries automatically from `PATH`, `npm`, `nvm`, `pnpm`, `bun`, and standalone installers, inheriting existing login/env.
* **UIA-First Payloads:** Send compact numbered UI Automation element trees (`win/ax.rs`) first; attach screenshots only when visual context is required.
* **Built-In `--doctor` Command:** One-click/CLI health check verifying microphone, STT engine, GPU/CPU, installed CLI binaries, API connectivity, and sign-in status.
* **Keyboard-First Approvals:** Confirmation cards support **`Enter`** (Approve/Run) and **`Esc`** (Deny/Stop).

---

## 5. UI & UX Design Specification (Right-Edge Dock + Raycast/iOS Settings)

Because the top-center bezel is reserved for **Isle Notch (`zickrian/isle`)**, A.R.G.U.S. anchors to the **right edge of the screen**, matching Isle's smooth iOS obsidian-glass aesthetic.

### 5.1 Visual Theme Tokens
* **Theme Modes:** **Black**, **Glass** (blurred background with smoked-glass opacity slider), and **Clear Glass**.
* **Primary Surface:** `rgba(12, 12, 16, 0.82)` + `backdrop-filter: blur(28px) saturate(160%)`.
* **Outer Hairline Border:** `1px solid rgba(255, 255, 255, 0.24)` — shifts by state: Idle (white), Listening (`#38BDF8`), AI Working (`#A78BFA`), Danger/Stop/Confirmation (`#EF4444`/amber), Safe/Done (`#22C55E`).
* **Inner Bento Sub-Cards:** `rgba(255, 255, 255, 0.05)` fill, `1px solid rgba(255, 255, 255, 0.08)` border, `14px` border radius.
* **Typography:** `Inter` / `Segoe UI Variable`, `#FFFFFF` primary, `rgba(255, 255, 255, 0.58)` secondary, `font-variant-numeric: tabular-nums`.
* **Zero-Frame-At-Rest Spring Physics:** `cubic-bezier(0.22, 1, 0.36, 1)` (`220–260 ms`), ticking only while moving (`0 fps` / `0%` CPU at rest).

### 5.2 Morphing States (Right-Edge Docked)
1. **Idle Dot (`~28 × 28 px`):** Minimal circular obsidian/glass orb tucked `8 px` from the right edge (vertically draggable). Quiet startup state (no Settings popup). Auto-hides with click-through in fullscreen videos/games.
2. **Hover Vertical Pill (`~48 × 240 px`):** Smoothly stretches vertically on hover into an iOS icon stack: **Mic / Ask**, **Calendar**, **Gmail**, **GitHub**, **PDF Notes**, **Activity**, and **Settings**. Handles pointer re-entry mid-collapse; ~300 ms mouse-leave debounce.
3. **Active Voice / Agent Strip (`~260 × 56 px` pop-out):** Triggered by `Ctrl+Shift+Space` or voice. Live waveform, streaming transcript, instant Tier 1 answers (`= 4`, `Opened Zed`), active tier badge, and red **Stop (`Esc×2`)** button (`< 200 ms`).
4. **Flyout Control Panel (`~360 × 440 px`):** Slides left (`8 px` gap) for **Calendar**, **Gmail**, **GitHub**, **Activity**, or the **PDF Markdown Notes Drawer**.
5. **Safety Confirmation Card (`~320 × 120 px`):** Amber/red hairline for send, delete, purchase, login, or password-field actions. Supports **`Enter`** (Approve) and **`Esc`** (Cancel).

### 5.3 Raycast / iOS-Style Settings UI (5 Instant-Apply Tabs)
1. **General & Dock:** Theme mode (Black / Glass / Clear Glass) + smoke slider, right-edge position, hover dwell delay, fullscreen auto-hide, quiet startup, global hotkey (`Ctrl+Shift+Space`).
2. **Assistant & Models:** Live orb/cursor preview, 3-Tier Router config, auto-detected CLIs (`agy`, Claude Code, Codex) with sign-in status, API keys (NVIDIA NIM / Gemini / OpenAI via Windows Credential Manager), effort level (`low`/`medium`), and **3-minute warm keep-alive** toggle.
3. **Voice:** Microphone picker, STT engine (Zipformer / Nemotron), language (English / Hindi / Hinglish), wake word, TTS voice, and one-click **`Run Diagnostics`** (`--doctor`).
4. **Modules & Pages:** Toggle switches and reorder controls for icons in the right-edge vertical pill + MCP server status.
5. **Privacy & Safety:** Non-bypassable safety gates, opt-in screen/text reading toggles, password-manager blackout, hide dock during screen share, and one-click **Clear Conversation**.

### 5.4 Windows / WebView2 Engineering Requirements
* Borderless topmost Win32 host (`WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`) with transparent **WebView2** (`DefaultBackgroundColor = transparent`).
* **Tight Dynamic HWND Resizing:** `28 × 28 px` when idle so transparent regions never block right-edge scrollbars.
* **Capture Exclusion:** `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`.
* **Event-Driven Updates:** Replace `settings_ui.rs`'s 350 ms HTTP polling with `PostWebMessageAsJson`.

---

## 6. Productivity Connectors (MCP Client) & PDF Study Companion

### 6.1 MCP Client (GitHub, Google Calendar, Gmail)
* Python **MCP Client Manager** using `modelcontextprotocol/python-sdk` (local `stdio` + remote `Streamable HTTP`) configured via JSON.
* **GitHub:** Official remote read-only MCP (`https://api.githubcopilot.com/mcp/readonly`).
* **Google Calendar:** Official Google Calendar MCP (`calendarmcp.googleapis.com`, Personal Mode OAuth).
* **Gmail:** Open-source Gmail/Workspace MCP server.
* **Safety:** Read-only scopes by default; every write action routes through `safety/gate.py` and triggers the `Enter`/`Esc` confirmation card.

### 6.2 PDF Study & Side-by-Side Notes Companion
* Extract text programmatically (never mouse drag-select across zoom levels), summarize via Tier 2, and add standard PDF underline/highlight annotations via **PyMuPDF** (`page.search_for(..., quads=True)` + `add_underline_annot` / `add_highlight_annot`).
* Save safely to a sibling copy (`*_annotated.pdf`) to prevent corrupting locked files.
* Render editable bullet-point notes in the right-edge **Markdown Notes Drawer** saved as plain `.md` files.
* **Licensing note:** PyMuPDF is AGPL-3.0 unless commercially licensed; review compatibility before bundling into any public MIT MSI (see [NOTICE.md](../NOTICE.md)).

---

## 7. Latency & Measurement Contract (Measure, Never Assume)

| Metric | Target | Measurement Formula |
| :--- | :--- | :--- |
| **Local Emergency Stop** | **< 200 ms** | Stop trigger → all queued actions cancelled and held input released |
| **Simple Local Command** | **< 500 ms** (Rust execution < 100 ms) | `T5 - T0` / `T6 - T0` |
| **Tool Call to UI Click** | **< 50 ms** (decoupled from 250–300 ms visual cursor spring) | `T5 - T3` |
| **Speech End to Cloud Action** | **~1 s** | `T5 - T0` |

Use a monotonic Rust clock and a request ID. Markers: **T0** last voiced input sample (or submit time) · **T1** endpoint detected · **T2** final transcript · **T3** tool request received · **T4** validation/approval complete · **T5** OS action dispatched · **T6** result visibly verified · **T7** first reply audio submitted to WASAPI. Always report **sample count, median, P95, failure rate, cancellations, and cold vs. warm** separately.

---

## 8. Master Phase Roadmap & 4-Week Sprint Plan

| Phase | Target Week | Scope & Exit Criteria | Status |
| :--- | :--- | :--- | :--- |
| **Phase 0** | Pre-sprint | Read-only repository, voice, UI, CI, and latency audit | **Complete** |
| **Phase 1** | Week 1 | Upstream `v0.3.1` (`3d37d8b`) merge onto `67ae321`, safety fixes preserved, clean transfer to standalone `harshwardhan1507/argus` (`main`) with updated CI triggers | **Complete** |
| **Phase 2** | Week 1 | Allowlist scrub of `telemetry.jsonl`, diagnose & fix packaged `fake:demo` timeout root cause, repair `check-desktop.ps1`, unify `< 200 ms` local Stop (`stop_request` + `Client::run_queue`), quiet startup (no Edge popup; `Ctrl+Shift+Space` active immediately) | **Complete** ([PR #4](https://github.com/harshwardhan1507/argus/pull/4), [PR #8](https://github.com/harshwardhan1507/argus/pull/8)) |
| **Phase 3** | Week 2 | 3-Tier Auto-Router: Tier 1 `jarvis.rs` (dynamic app/file launcher unified with `Client::open`, math, media keys, screenshots), Tier 2 NVIDIA NIM / Gemini Live streaming WASAPI audio (`Client::pump` binary audio), Tier 3 `agy` CLI (`--effort low`, `--json-schema`, `--print-timeout`, 3-min warm keep-alive), `--doctor`, `"2 + 2"` & `"Write 1, 2, 3 in Notepad"` gates | **Complete** ([PR #11](https://github.com/harshwardhan1507/argus/pull/11) — `--doctor`, NVIDIA NIM Tier 2 routing; live-hardware voice/LLM gates remain **UNVERIFIED**) |
| **Phase 4** | Week 2 | Fix Background targeting (`resolve_target` / `no_target_app`), newest-frame-only capture with frame-age telemetry & vault-masking tests, local-first numbered UIA controls (`win/ax.rs`) | **Complete** ([PR #12](https://github.com/harshwardhan1507/argus/pull/12)) |
| **Phase 5** | Week 2 | Remove corner sweep fallback, click-through (`WS_EX_TRANSPARENT`) spring cursor decoupled from `< 50 ms` execution, numbered control badges, 100%/125%/150% mixed-DPI verification | **Complete** ([PR #13](https://github.com/harshwardhan1507/argus/pull/13), `b374ca2`; live GDI badge wire-up and real mixed-DPI hardware QA remain **UNVERIFIED**) |
| **Phase 6** | Week 3 | Mockup approval first → Right-edge dot/hover pill/flyout + 5-tab Raycast/iOS WebView2 Settings UI (`PostWebMessageAsJson`, tight HWND resizing, `WS_EX_NOACTIVATE`, `WDA_EXCLUDEFROMCAPTURE`), modularize `win/app.rs` | **In Review** (`phase6/right-edge-dock`: mockups approved; `dock.rs`, `win/dock_host.rs`, and `ui/` assets complete; `wry`/`webview2-com` embedding & `win/app.rs` modularization remain) |
| **Phase 7** | Week 4 | Build & verify `Freefall-windows-x64.msi` (or rebranded A.R.G.U.S. MSI), optional secret-gated Authenticode signing + [SmartScreen reputation](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation) check, clean-install & human voice acceptance checklist | Planned |
| **Phase 8** | Weeks 3–4 | Python MCP Client (GitHub readonly, Google Calendar, Gmail) glass briefing cards, PyMuPDF PDF Study Companion + right-edge Markdown Notes drawer, and A.R.G.U.S. persona/wake-word polish | Planned *(stretch-scoped after core Phases 2–5)* |

---

## 9. Windows Workflow Coverage

* [CI](../.github/workflows/ci.yml) runs fast lint on code PRs and full Windows Python and Rust suites on `main` and on demand.
* [Schema validation](../.github/workflows/schema.yml) runs for protocol or schema-test changes and on demand.
* [Windows desktop build](../.github/workflows/windows-desktop-build.yml) builds the MSI and runs its installed-app smoke test on demand.
* [Security](../.github/workflows/security.yml) and [CodeQL](../.github/workflows/codeql.yml) run weekly and on demand.
