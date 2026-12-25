---
title: Voice & Audio Pipeline
tags:
  - argus
  - voice
  - wasapi
  - stt
  - tts
status: audited
phase: Phase 3
updated: 2026-12-25
---

# Voice & Audio Pipeline

## Existing Implemented Components
- **Capture:** Windows WASAPI (`24 kHz`, mono, `PCM16`) in `clients/windows/src/win/voice.rs`
- **Noise Filter:** Optional 75 Hz high-pass filter
- **Local English STT:** Sherpa-ONNX Zipformer (`27–41 ms` final compute)
- **Local Multilingual STT:** Nemotron 3.5 Streaming 600M (`276–313 ms` final compute)
- **Fallback STT:** Windows Speech + buffered fallback
- **Wake Word:** Currently `"Hey JARVIS"` → **Target:** `"Hey Argus"` / `"Argus"` (benchmark false-positive rate on real mic audio)
- **TTS Output:** Kokoro 82M (`1.15–1.56 s` first buffer) + Windows SAPI fallback (`speaker.rs`)
- **Memory Footprint (Historical):** ~984 MiB idle (Nemotron + Kokoro), ~1.15 GiB in wake mode

---

## Three Critical Bottlenecks Identified in Phase 0

1. **550 ms Silence Detection Blows the `< 500 ms` Budget (`app.rs:247`):**
   - Waiting `550 ms` of silence *plus* `379–576 ms` dispatch puts automatic voice commands at `929–1,126 ms` before the app even launches.
   - **Fix:** Tune aggressive endpointing for short Tier 1 local commands and stream audio continuously for cloud requests.
2. **Cloud AI Waits for Final Local Transcript:**
   - Currently: `Speak → Silence (550 ms) → Local STT → Send Text → AI`.
   - **Phase 3 Target:** Stream 24 kHz PCM16 WASAPI audio directly into persistent `live/gemini.py` or `live/openai.py` sessions so the cloud processes speech *while* you talk.
   - **Bug to Fix:** `clients/core/src/session.rs` (`Client::pump`) currently ignores/drops incoming `Incoming::Binary(_)` audio frames from the live backend. Wire these directly into low-latency audio playback.
3. **Spoken Barge-In / Interruption During Playback:**
   - Currently microphone capture is muted/coordinated during TTS playback, preventing natural spoken *"Stop"* mid-sentence.
   - **Target:** Support echo-aware barge-in + instant hardware/hotkey Stop (`Esc×2` / Stop button `< 200 ms`).

---

## Privacy Rule (Isle Pattern)
- Run STT **on demand** only while A.R.G.U.S. is actively listening.
- Keep captured audio **in RAM only** until transcribed/streamed—never write raw voice audio to disk.

---

## Related Notes
- [[3-Tier AI Auto-Router]]
- [[Latency Goals & T0-T7 Telemetry]]
- [[Manual Hardware & Voice Acceptance Checklist]]
