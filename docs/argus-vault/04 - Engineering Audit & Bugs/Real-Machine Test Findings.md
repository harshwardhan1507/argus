---
title: Real-Machine Test Findings
tags:
  - argus
  - bugs
  - testing
  - windows
status: confirmed-on-hardware
updated: 2026-12-25
---

# Real-Machine Test Findings (Windows Laptop)

Direct observations from testing the current Freefall Windows build on the target laptop (Intel i5 / Intel Arc / 16 GB RAM), mapped to their exact root causes.

---

## 5 Confirmed Hardware Bugs

| # | Observed Behavior | Root Cause | Mandatory Fix & Phase |
| :--- | :--- | :--- | :--- |
| **1** | **"Open Spotify"** and **"Open Notepad"** work, but **"Open Zed"** and **"Open File Explorer"** enter `"thinking"` and stall. | `jarvis.rs` only matches a small hardcoded app list; everything else falls through to the AI brain where `session.rs:716` returns unsupported for `open`. | Dynamic Windows app discovery (Start Menu `.lnk`, App Paths registry, `PATH`, `explorer.exe`) + fix `session.rs:716` (**Phase 2/3**). |
| **2** | **"Write 1, 2, 3 in Notepad"** and even **"2 + 2"** get stuck in `"thinking"` and interrupt/time out. | `agy:default` CLI subprocess is stalling/timing out silently, AND `win/app.rs:439` drops the foreground window in Background mode (`no_target_app`). | Add Tier 1 local math (`fend-core`), wire Tier 2 Fast Free API (NVIDIA NIM / Gemini), add `--print-timeout` + `stderr` logging to `agy`, and fix `win/app.rs:439` (**Phase 2/3/4**). |
| **3** | **Mouse moves in a fixed upward right-to-left top-corner path** instead of moving to real targets. | Cursor isn't receiving real UIA/AI target coordinates and runs a fallback/predefined sweep. | Remove predefined corner sweep; drive `motion.rs` strictly from real `win/ax.rs` bounding boxes (**Phase 5**). |
| **4** | **Basic tasks (open files, write, read)** fail. | Local router lacks file/write/read handlers and routes them to the stalled AI brain. | Add local file/dictation/media/screenshot handlers in `jarvis.rs` + verify `"2 + 2"` and `"write 123 in Notepad"` acceptance gates (**Phase 2/3/4**). |
| **5** | **Settings window pops up on launch** instead of cursor-only + `Ctrl+Shift+Space`. | `win/app.rs` auto-launches the Edge `--app` Settings window on startup. | Quiet startup into tray + right-edge `28×28` dot + cursor only; `Ctrl+Shift+Space` triggers listening; Settings opens only on demand (**Phase 2 & 6**). |

---

## Related Notes
- [[Phase 0 Repository & Codebase Audit]]
- [[3-Tier AI Auto-Router]]
- [[Manual Hardware & Voice Acceptance Checklist]]
