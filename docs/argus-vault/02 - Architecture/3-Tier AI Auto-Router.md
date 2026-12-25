---
title: 3-Tier AI Auto-Router
tags:
  - argus
  - architecture
  - ai-router
  - nvidia-nim
  - agy-cli
  - gemini-live
status: planned
phase: Phase 3
updated: 2026-12-25
---

# 3-Tier AI Auto-Router

A.R.G.U.S. never uses an LLM to decide which LLM to call. Deterministic `< 1 ms` routing sends every request to the fastest $0 tier capable of handling it, with automatic fallback escalation.

```mermaid
flowchart LR
    REQ["User Request"] --> T1{"Matches Local Rust<br/>(jarvis.rs)?"}
    T1 -->|Yes| LOCAL["Tier 1: Native Rust<br/><100 ms · $0"]
    T1 -->|No| CHECK{"Heavy / Multi-Step<br/>or Explicit 'Deep'?"}
    CHECK -->|No| T2["Tier 2: Fast Free API<br/>NVIDIA NIM / Gemini Live<br/>~0.5–1.5 s · $0"]
    CHECK -->|Yes| T3["Tier 3: agy CLI<br/>3-Min Warm Keep-Alive<br/>--effort low/medium · $0"]
    T2 -->|"Fails 2x or needs_deep_reasoning"| T3
    T3 -->|"Timeout / Rate Limit"| T2
```

---

## Tier Comparison

| Tier | Engine | Latency Target | Cost | Best Used For |
| :--- | :--- | :--- | :--- | :--- |
| **Tier 1: Local Rust** | `jarvis.rs` + `fend-core`/`evalexpr` + `SendInput` + `ShellExecuteW` | **< 100–300 ms** | **$0** | Math (`2 + 2`), media keys (play/pause/skip/stop), screenshots, dynamic app/file launching (Notepad, Spotify, Zed, File Explorer), instant **Stop** |
| **Tier 2: Fast Free API** | **NVIDIA NIM** (`integrate.api.nvidia.com/v1` — verify exact active model slugs in Phase 3) & **Google AI Studio Free** (`gemini-live-1`; `gemini-live-duplex-1` opt-in due to free-tier daily cap) | **~0.5–1.5 s** | **$0** (no credit card; NIM ~40 RPM) | Quick Q&A, writing into Notepad, Chrome/YouTube control (`seek 1:30`), numbered UIA clicks, Calendar/Gmail/GitHub summaries |
| **Tier 3: Heavy CLI** | Background **`agy`** subprocess (optional Claude Code / Codex auto-discovery) | **~2–6+ s** | **$0** (existing plan) | Complex multi-app tasks (*"Open Paint and draw a house"*), deep code/file analysis, long reasoning chains |

---

## Isle-Inspired CLI Lifecycle (`providers/agy.py` Upgrades)

Borrowed from `zickrian/isle`'s lightweight `isled` architecture:
1. **3-Minute Warm Keep-Alive:** Keep the `agy` subprocess warm *during* a task and for **3 minutes afterward** so follow-ups are instant—then shut it down cleanly to **0% CPU** and free RAM (preventing 16 GB RAM pressure and runaway context bloat).
2. **Fast, Non-Hanging Flags:** Launch with `--effort low` (escalatable to `medium`), `--input-format stream-json --output-format stream-json`, `--json-schema` (matching Tier 2's exact tool contract), and `--print-timeout` so a stalled turn never freezes A.R.G.U.S. in `"thinking"`.
3. **Auto-Discovery + Inherited Environment:** Auto-detect CLI binaries from `PATH`, `npm`, `nvm`, `pnpm`, `bun`, or standalone installers, inheriting existing sign-in state.
4. **Capture `stderr`:** Log sanitized `stderr` diagnostics so auth prompts or CLI errors surface immediately instead of silent timeouts.
5. **UIA Text First, Temp JPEGs Only When Needed:** Do not write temp JPEGs to disk for text/UIA-solvable tasks (`"2 + 2"`, `"write 123 in Notepad"`).
6. **`--doctor` Diagnostic Check:** One-click health check verifying STT engine, installed CLIs, sign-in status, and API connectivity.

> [!warning] Antigravity Terms of Service Note
> Consumer Antigravity subscriptions restrict spawning `agy -p` as a backend inside third-party agent frameworks. A.R.G.U.S. treats `agy` as an optional local CLI invoked at the user's own discretion, while keeping **NVIDIA NIM Free** and **Google AI Studio Free** as first-class, fully compliant primary cloud backends.

---

## Unified Action Contract (`server/dispatch.py`)
Both Tier 2 (function calling) and Tier 3 (`--json-schema`) emit the **exact same action schema**:
- `click(element_id)` — resolved locally to real screen `(x, y)` via `win/ax.rs`
- `type(text)` — guarded by password-field & safety checks
- `press_key(keys)` — e.g., YouTube `L`/`K`/`Space`, shortcuts
- `open_app(name)` — unified between `jarvis.rs` (`launch`) and `session.rs` (`Client::open`)
- `speak(text)` / `show_card(payload)` — renders in [[Right-Edge Floating Dock (Isle Theme)]]

---

## Related Notes
- [[System Architecture Overview]]
- [[Voice & Audio Pipeline]]
- [[Screen Capture & UI Automation]]
- [[Latency Goals & T0-T7 Telemetry]]
