---
title: Manual Hardware & Voice Acceptance Checklist
tags:
  - argus
  - testing
  - qa
  - checklist
  - voice
status: unverified
phase: Phase 7
updated: 2026-12-25
---

# Manual Hardware & Voice Acceptance Checklist

All hardware-dependent items remain **UNVERIFIED** until tested on the physical Windows laptop.

---

## Test A — Microphone & Speech Recognition
- [ ] Open Voice Diagnostics → **Run Diagnostics (`--doctor`)** and verify active STT engine (Zipformer / Nemotron).
- [ ] Test microphone capture and recognition-only mode on:
  - [ ] *"Open Notepad"*
  - [ ] *"Open Google Chrome"*
  - [ ] *"Open Zed"* & *"Open File Explorer"*
  - [ ] *"Calculator kholo"* (Hinglish)
  - [ ] *"Please open sound settings"* (longer utterance)
  - [ ] *"Stop"* (short interruption word)
  - [ ] Quiet speech & background noise trials
  - [ ] Indian English, Hindi, and Hinglish accents

## Test B — Tier 1 Local & Tier 2/3 AI Core Gates
- [ ] **Startup UX:** Launching A.R.G.U.S. shows ONLY the right-edge `28×28` dot + cursor (NO Settings popup); `Ctrl+Shift+Space` activates listening.
- [ ] **Dynamic Apps:** *"Open Notepad"*, *"Open Spotify"*, *"Open Zed"*, *"Open File Explorer"* all launch locally (`< 500 ms`).
- [ ] **Local Math & Media:** *"2 + 2"* flashes `= 4` without stalling; *"Pause"* / *"Play"* / *"Skip"* control media; *"Take a screenshot"* saves cleanly.
- [ ] **Basic Typing:** *"Write 1, 2, 3 in Notepad"* actually types `123` into Notepad without stealing focus in Background mode.
- [ ] **Browser/YouTube Flow:** *"Open this Chrome tab, find [video], play it, and fast forward to 1 minute 30 seconds."*

## Test C — Emergency Stop & Safety Gate
- [ ] Trigger a multi-step harmless action → hit **Stop** (`Esc×2` / red pill) → verify remaining queued actions NEVER execute (`< 200 ms`).
- [ ] Submit a fresh request immediately after Stop → verify clean recovery.
- [ ] Trigger a send/delete/password-field action → verify amber/red confirmation card appears; `Esc` denies, `Enter` approves.
- [ ] Verify `telemetry.jsonl` contains **zero** raw spoken transcripts or typed text.

## Test D — Right-Edge Dock, Cursor & DPI
- [ ] Hover the `28×28` right-edge dot → expands smoothly into `48×240` vertical pill; test re-entering mid-collapse.
- [ ] Confirm right-edge scrollbars in Chrome, Zed, and Notepad are NEVER blocked when idle.
- [ ] Confirm top-center **Isle Notch** is completely unobstructed.
- [ ] Verify floating cursor is **100% click-through** and moves strictly to real UIA targets (no corner sweep).
- [ ] Verify alignment at **100%**, **125%**, and **150%** display scaling (and multi-monitor if connected).
- [ ] Verify `WDA_EXCLUDEFROMCAPTURE` hides the dock during screen capture/screen share.

## Test E — Persona, MCP & PDF Companion
- [ ] *"Argus, good morning."* → calm butler greeting + Calendar/Gmail/GitHub briefing card.
- [ ] *"Argus, what's the status of my projects?"* → GitHub MCP card lists active issues/PRs.
- [ ] Open a PDF → *"Argus, summarize this PDF, underline key points, and take bullet notes side by side."* → verifies `*_annotated.pdf` underlines + docked `.md` Notes drawer.

## Test F — Clean MSI Install (Phase 7)
- [ ] Install `Freefall-windows-x64.msi` cleanly from Start Menu.
- [ ] Run `fake:demo` → Stop → fresh request.
- [ ] Verify upgrade-in-place and clean uninstall.

---

## Related Notes
- [[00 - Home (MOC)]]
- [[Real-Machine Test Findings]]
- [[Latency Goals & T0-T7 Telemetry]]
