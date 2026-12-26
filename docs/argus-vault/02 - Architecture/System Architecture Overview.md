---
title: System Architecture Overview
tags:
  - argus
  - architecture
  - rust
  - python
  - win32
status: audited
updated: 2026-12-25
---

# System Architecture Overview

A.R.G.U.S. preserves and extends Freefall's three-layer architecture, adding the [[3-Tier AI Auto-Router]], [[MCP Client & Connectors]], and the [[Right-Edge Floating Dock (Isle Theme)]].

```mermaid
flowchart TD
    U["User Voice / Ctrl+Shift+Space / Right-Edge Dock"] --> WASAPI["Windows WASAPI Mic (24 kHz PCM16)"]
    WASAPI --> STT["Local STT (Zipformer / Nemotron) OR Live Audio Stream"]
    STT --> ROUTER["Tier 1: Rust Router (jarvis.rs)"]

    ROUTER -->|"Math / Media / Dynamic App / Stop (<100 ms)"| EXEC["Native Rust Executor (win/ax.rs + win/input.rs)"]
    ROUTER -->|"Complex / AI Request"| WS["Local WebSocket (ws://127.0.0.1:8765/v1/session)"]

    WS --> BRAIN["Python AI Brain (server/session.py + dispatch.py)"]
    BRAIN -->|"Tier 2: Fast Interactive (~0.5-1.5 s)"| API["NVIDIA NIM Free / Gemini Live Free"]
    BRAIN -->|"Tier 3: Heavy Multi-Step"| CLI["Background agy CLI (3-min warm keep-alive, --effort low)"]
    BRAIN -->|"Calendar / Gmail / GitHub"| MCP["Python MCP Client (stdio / Streamable HTTP)"]
    BRAIN -->|"PDF Study Mode"| PDF["PyMuPDF Annotator + Markdown Notes"]

    API --> GATE["Code-Enforced Safety Gate (safety/gate.py)"]
    CLI --> GATE
    MCP --> GATE

    GATE -->|"Approved Action (element_id / coords)"| EXEC
    EXEC --> WIN["Windows Apps (Chrome, Zed, Notepad, Paint)"]
    WIN --> CAP["WGC D3D11 Capture + Numbered UIA Tree"]
    CAP --> BRAIN

    EXEC --> CURSOR["Click-Through Spring Cursor (motion.rs)"]
    BRAIN --> DOCK["Right-Edge WebView2 Dock & Flyout Cards"]
```

---

## Layer A — Native Windows Client (Rust)
- **Language / Crate:** Rust + Microsoft `windows` crate `v0.62.2`
- **Key Modules:**
  - `clients/windows/src/win/app.rs` (~3,038 lines post-merge — target for modularization in Phase 6)
  - `clients/windows/src/win/capture.rs` — Windows Graphics Capture + Direct3D 11 newest-frame draining
  - `clients/windows/src/win/ax.rs` — Microsoft UI Automation (`InvokePattern`, `ValuePattern`, `TogglePattern`)
  - `clients/windows/src/win/input.rs` — Background window messages & foreground `SendInput`
  - `clients/windows/src/win/monitor.rs` — Physical input hooks & double-`Esc` interruption
  - `clients/windows/src/jarvis.rs` — Tier 1 local deterministic command router
  - `clients/windows/src/fsm.rs` — Request state machine, timeouts, and `T0–T7` timing records
  - `clients/windows/src/motion.rs` — Spring/Bézier cursor animation engine

## Layer B — Shared Rust Core (`clients/core`)
- `clients/core/src/session.rs` & `transport.rs`
- Manages local WebSocket (`ws://127.0.0.1:8765/v1/session`), auth, command queues, coordinate mapping, private app targeting, interruption, and confirmation flows.
- **Critical fixes planned:**
  - Stop dropping incoming binary audio frames (`session.rs` `Client::pump`)
  - Unify UI cancellation flag with command queue (`session.rs` `Client::run_queue`)
  - Implement `open_app` in shared session (`session.rs` `Client::open`)

## Layer C — Python AI Brain (`src/freefall`)
- `server/session.py` & `server/dispatch.py` — Unified action contract across Tier 2, Tier 3, and MCP
- `safety/gate.py` — Code-enforced non-bypassable safety confirmations
- `live/agent.py`, `live/gemini.py`, `live/openai.py` — Persistent realtime voice/vision streaming
- `providers/agy.py` — Persistent Antigravity CLI subprocess (upgraded with 3-min warm keep-alive, `--effort low`, `--print-timeout`, `--json-schema`)
- **New Modules (Phases 3–8):**
  - OpenAI-compatible NVIDIA NIM provider
  - Python MCP Client manager (`modelcontextprotocol/python-sdk`)
  - PyMuPDF PDF annotator & Markdown notes writer

---

## Why Not Electron (Opensky) or Local Ollama?
- **No Electron:** Rust gives `< 50 ms` UIA clicks, `< 200 ms` local Stop, and ~10–30 MB UI overhead instead of a second Chromium instance. We adopt Opensky's *UX patterns* (numbered UIA controls, local-first active-window checks) natively in Rust.
- **No Local Ollama Vision:** On **Intel Core i5 + Intel Arc iGPU + 16 GB shared RAM**, local VLMs compete with Windows, Chrome, and the ~1 GB voice stack, falling back to CPU or taking multiple seconds per screenshot. Local compute is reserved strictly for Rust + lightweight STT (Zipformer ~30–40 ms).

---

## Related Notes
- [[3-Tier AI Auto-Router]]
- [[Phase 0 Repository & Codebase Audit]]
- [[Right-Edge Floating Dock (Isle Theme)]]
