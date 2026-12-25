---
title: A.R.G.U.S. — Master Hub (MOC)
aliases:
  - ARGUS Home
  - Master Hub
tags:
  - argus
  - moc
  - windows
  - rust
status: active-development
updated: 2026-12-25
---

# A.R.G.U.S. — Autonomous Reasoning and General Utility System

> [!quote] Signature Interaction
> **You:** *"Argus, good morning."*
> **A.R.G.U.S.:** *"Good morning, sir. I've prepared your daily briefing."*
>
> **You:** *"Argus, what's the status of my projects?"*
> **A.R.G.U.S.:** *"I've reviewed your active projects. There are three items requiring your attention."*
>
> **You:** *"Argus, take care of it."*
> **A.R.G.U.S.:** *"Certainly, sir."*

---

## Project Snapshot

| Property | Value |
| :--- | :--- |
| **Codename** | **A.R.G.U.S.** (*Autonomous Reasoning and General Utility System*) |
| **Codebase Base** | Standalone repo [`harshwardhan1507/argus`](https://github.com/harshwardhan1507/argus) (`main`), based on `walidboulanouar/freefall` v0.3.1 (MIT) |
| **Local Workspace** | `D:\Programming\ARGUS` (Windows build 26300; backup fork intact at `D:\Programming\Freefall-Windows`) |
| **Target Hardware** | Intel Core i5 · Intel Arc iGPU · 16 GB RAM |
| **Core Stack** | Native Rust (`windows` 0.62.2) + Shared `clients/core` + Python AI Brain + Embedded WebView2 |
| **Budget Constraint** | **$0 / month** (Local Rust + Free Cloud APIs + Existing Antigravity CLI plan + Official MCPs) |
| **Timeline** | **1-Month (4-Week) Sprint** |
| **Current Phase** | Phase 1 & Standalone Repo Transfer Complete → Ready for **Phase 2** |

---

## Vault Navigation (Map of Content)

### 01 — Identity & Persona
- [[A.R.G.U.S. Vision & Identity]] — Name, JARVIS-inspired persona, wake word, voice tone, and core philosophy
- [[Target Workflows & Use Cases]] — Morning briefing, YouTube/Chrome control, Notepad/Zed, Paint, Calendar/Gmail/GitHub, PDF study

### 02 — Architecture
- [[System Architecture Overview]] — Three-layer architecture (Rust Win32, Shared Core, Python Brain) & Mermaid diagrams
- [[3-Tier AI Auto-Router]] — Tier 1 Native Rust (<100 ms) → Tier 2 Fast Free API (NVIDIA NIM / Gemini Live) → Tier 3 `agy` CLI (3-min warm keep-alive)
- [[Voice & Audio Pipeline]] — WASAPI 24 kHz, Zipformer/Nemotron, Kokoro/SAPI, streaming live voice & barge-in
- [[Screen Capture & UI Automation]] — WGC D3D11 newest-frame capture, `win/ax.rs` numbered UIA controls, Background targeting fix
- [[MCP Client & Connectors]] — Python MCP SDK client connecting GitHub, Google Calendar, and Gmail into glass HUD cards
- [[PDF Study & Notes Companion]] — PyMuPDF underlining/highlighting + docked right-edge Markdown Notes drawer

### 03 — UI & Design System
- [[Right-Edge Floating Dock (Isle Theme)]] — Idle `28×28` dot → Hover `48×240` vertical pill → Flyout `360×440` card (coexists with top Isle Notch)
- [[Raycast-iOS Settings UI]] — 5 instant-apply dark-glass tabs replacing the separate Edge `--app` window
- [[Click-Through Spring Cursor]] — `motion.rs` spring physics, `WS_EX_TRANSPARENT`, 100/125/150% DPI, numbered badges

### 04 — Engineering Audit & Bugs
- [[Phase 0 Repository & Codebase Audit]] — Complete read-only audit of commit `67ae321` vs upstream `3d37d8b`
- [[Real-Machine Test Findings]] — The 5 concrete bugs observed on the actual Windows laptop
- [[GitHub Docs Sync & References]] — Upstream v0.3.1 changelog + PowerShell script to sync raw repo docs from `D:\Programming\Freefall-Windows`

### 05 — Safety, Privacy & Benchmarks
- [[Safety Gate & Privacy Contract]] — Non-bypassable confirmations, password blackout, telemetry scrubbing, hard Git guardrails
- [[Latency Goals & T0-T7 Telemetry]] — `<200 ms` Stop, `<500 ms` local, `<50 ms` click, `~1 s` cloud + T0–T7 measurement contract

### 06 — Roadmap & Execution
- [[1-Month (4-Week) Sprint Plan]] — Week-by-week delivery targets
- [[Phase 0-8 Detailed Roadmap]] — Complete phase-by-phase engineering checklist
- [[Persistent Agent Master Prompt]] — Ready-to-paste specification for local GPT persistent mode

### 07 — Testing & QA
- [[Manual Hardware & Voice Acceptance Checklist]] — Tests A–E, Indian English/Hindi/Hinglish voice checks, DPI & clean MSI install
