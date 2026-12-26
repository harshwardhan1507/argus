---
title: 1-Month (4-Week) Sprint Plan
tags:
  - argus
  - roadmap
  - sprint
status: active
updated: 2026-12-25
---

# A.R.G.U.S. — 1-Month (4-Week) Sprint Plan

Designed to deliver the complete personal Windows AI assistant on a single student developer schedule without scope-creep stalls.

---

## Week 1 — Rock-Solid Foundation (Phases 1 & 2)
- [x] **Phase 1:** Merged `upstream/main` (`3d37d8b` / v0.3.1) onto `67ae321`, preserving all safety fixes (`7f4b77f`), and cleanly transferred to standalone public repo `harshwardhan1507/argus` (`main`, `6bc03a4`).
- [ ] **Phase 2:** Diagnose & fix packaged `fake:demo` timeout with sanitized stage logs; update `check-desktop.ps1` for current UI; scrub `telemetry.jsonl`; unify Stop cancellation (`< 200 ms`).
- [ ] **Quick UX Fix:** Launch quietly (tray + cursor/dot only, NO Edge Settings popup on startup) and verify `Ctrl+Shift+Space`.

## Week 2 — Fast Brain & Real Control (Phases 3, 4 & 5)
- [ ] **Phase 3:** Build [[3-Tier AI Auto-Router]]:
  - Tier 1 (`jarvis.rs`): local math (`fend-core`), media keys, screenshots, dynamic Start Menu/App Paths/PATH app launcher (Spotify, Notepad, Zed, File Explorer).
  - Tier 2 (Fast Free API): NVIDIA NIM + Google AI Studio Free (`gemini-live-1`; `gemini-live-duplex-1` opt-in), streaming WASAPI audio & fixing `session.rs` (`Client::pump`) binary audio playback.
  - Tier 3 (`agy` CLI): `--effort low`, `--json-schema`, `--print-timeout`, **3-minute warm keep-alive**, `--doctor` check.
  - Pass `"2 + 2"` and `"Write 1, 2, 3 in Notepad"` end-to-end gates.
- [ ] **Phase 4:** Fix `win/app.rs` (`resolve_target`) Background targeting bug, newest-frame capture, local-first UIA inspection, and numbered UIA control IDs.
- [ ] **Phase 5:** Fully click-through spring cursor (`motion.rs`), delete fixed corner sweep, render numbered control badges, verify 100/125/150% DPI.

## Week 3 — Isle-Style Right-Edge UI & MCP Connectors (Phase 6 + Connectors)
- [ ] **Phase 6 Mockup & Build:** Approve interactive HTML mockup, then replace `settings_ui.rs` with embedded WebView2:
  - Right-edge `28×28` dot → `48×240` hover vertical pill → `360×440` flyout card (`WDA_EXCLUDEFROMCAPTURE`, `WS_EX_NOACTIVATE`, zero-frame-at-rest spring clock, `PostWebMessageAsJson`).
  - 5-tab [[Raycast-iOS Settings UI]] (instant-apply).
  - Begin modularizing ~3,038-line `win/app.rs`.
- [ ] **MCP Client:** Add Python MCP SDK client connecting **GitHub** (official remote readonly), **Google Calendar** (official Personal Mode), and **Gmail** → render morning briefing & project status cards.

## Week 4 — PDF Study Companion, Polish & MSI (Phase 7 + PDF Mode)
- [ ] **PDF Companion:** Add PyMuPDF underline/highlight annotator (safe `*_annotated.pdf` copy) + docked right-edge Markdown Notes drawer.
- [ ] **Persona Polish:** Wake word `"Argus"`, signature greeting & status replies, `Enter`/`Esc` safety cards.
- [ ] **Phase 7 Release:** Build & verify `Freefall-windows-x64.msi` in GitHub Actions, add optional secret-gated code-signing step, and complete [[Manual Hardware & Voice Acceptance Checklist]].

---

## Related Notes
- [[Phase 0-8 Detailed Roadmap]]
- [[Persistent Agent Master Prompt]]
- [[00 - Home (MOC)]]
