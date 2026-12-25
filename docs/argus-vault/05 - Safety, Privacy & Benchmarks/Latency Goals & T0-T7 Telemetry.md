---
title: Latency Goals & T0-T7 Telemetry
tags:
  - argus
  - latency
  - benchmarks
  - telemetry
status: locked
updated: 2026-12-25
---

# Latency Goals & T0–T7 Telemetry Contract

**Rule:** Measure every stage on real builds; never assume performance from historical numbers.

---

## Target Latency Budget

| Metric | Target | Formula | Current Status (Phase 0) |
| :--- | :--- | :--- | :--- |
| **Local Emergency Stop** | **`< 200 ms`** | Stop trigger → queue drained & idle | At risk (250 ms UI watchdog + split flags) |
| **Simple Local Command** | **`< 500 ms`** (goal `< 100–300 ms`) | `T6 - T0` (or `T5 - T0`) | Exceeded (550 ms default silence threshold) |
| **Tool Call to UI Click** | **`< 50 ms`** | `T5 - T3` | Unmeasured (decouple from 250–300 ms cursor glide) |
| **Speech End to Cloud Action** | **`~1.0 s`** | `T5 - T0` | Unmet (currently waits for local STT + slow CLI) |

---

## Standardized T0–T7 Stage Timestamps

```text
T0  Last spoken sound
T1  Recording endpoint detected
T2  Final transcript available (Tier 1 / STT path)
T3  Tool request received by desktop client
T4  Action authorized (safety gate passed)
T5  Windows action dispatched (UIA invoke / SendInput / ShellExecuteW)
T6  Result visibly verified
T7  First audible response (TTS / live audio playback)
```

### Reporting Rules
- Separate **Tier 1 (Local Rust)**, **Tier 2 (Fast Free API)**, and **Tier 3 (`agy` CLI)** metrics.
- Report **Median (P50)**, **P95**, **Failure Rate**, and **Cold-Start vs. Warm-Session** separately.
- Never drop failed or timed-out requests from telemetry summaries.

---

## Historical Baseline (From `docs/windows-voice-diagnostics.md` — Re-verify on Current Build)
- Whisper buffered STT: `3.54–4.13 s`
- Zipformer final compute: `27–41 ms`
- Nemotron 600M final compute: `276–313 ms`
- Transcript to local dispatch: `33–73 ms`
- Kokoro 82M first audio buffer: `1.15–1.56 s`
- Antigravity CLI warm follow-up: `~2.9 s` (plus known `6–7 s` TTFT floor spikes)

---

## Related Notes
- [[3-Tier AI Auto-Router]]
- [[Voice & Audio Pipeline]]
- [[Manual Hardware & Voice Acceptance Checklist]]
