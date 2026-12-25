# Windows voice diagnostics and acceptance

## Setup and use

The x64 speech pack is optional. Its recognizers, wake detector, and synthesizer run offline through the pinned Sherpa-ONNX 2.0.4 CPU DLLs. Install it once from the checkout, then restart Freefall.

```powershell
powershell.exe -NoProfile -File .\scripts\Install-SpeechPack.ps1 -Multilingual
```

Omit `-Multilingual` for the smaller English pack. The installer checks each archive against a pinned SHA-256 digest and installs under `%LOCALAPPDATA%\Freefall\speech`. To install from local archives, pass `-ArchiveCache` with a directory containing the upstream filenames. Windows PowerShell, curl.exe and tar.exe are sufficient to install the pack. The app needs the DLLs and model files at runtime. Building the desktop client requires Rust as documented in the [Windows client README](../clients/windows/README.md). The existing brain and legacy buffered recognizers still use the packaged or source Python runtime.

1. Open **Voice Diagnostics** from the Freefall tray. **Check speech engine** displays the actual loaded model. **Test microphone** shows PCM delivery and input level, and **Test speech recognition** displays the final words without executing them.
2. Press the voice shortcut shown in the sidebar and say “Open Notepad.” The silence setting controls when recording ends. Press the shortcut again to finish manually. Use **Stop** or press Esc twice to cancel.
3. Select **Hey JARVIS** in **Listening mode** to enable wake detection. Say “Hey JARVIS,” wait for **Ready for your command**, then speak. The wake phrase and command use separate utterances. **Continuous conversation** resumes listening after each turn and can accept speech without a wake phrase. Switch to **Push to talk** to turn off background capture.
4. Select George or Lewis in **Speech Output** and click **Test text-to-speech**. Confirm you can hear both sentences. The selected Windows output endpoint applies to Kokoro. The Windows voice uses the system playback configuration.
5. Press the voice shortcut during playback to interrupt and start another request. Speech capture and output share a playback guard plus a short settling interval to block the app's own voice from reaching recognition. Spoken barge-in and acoustic echo cancellation are outside this build.
6. Try mute, unmute, “Set volume to 30 percent,” “Next track,” “Switch windows,” “Open sound settings,” “Search files for notes,” and “Take a screenshot.” Screenshots use the monitor under the cursor and save a JPG in **Pictures → Freefall**. **Close this window** asks for confirmation. Existing Guide and Private mode restrictions still apply.

Hands-free capture retries after a device failure. A named device remains selected and is retried as it reconnects. Use **Refresh devices** if changing endpoints. Windows **System → Sound → Input** shows input levels. **Privacy & security → Microphone** controls desktop capture permission.

## Root cause

- The historical application recorded 105 ms in Initializing and 15,181 ms in Listening, with no Transcribing stage. Automatic submission failed to advance the listening state, so its watchdog could stop an already submitted request. The current checkout already had explicit request-scoped capture and transcription transitions before this overhaul.
- More recent logs showed PCM delivery, onset, automatic endpointing and recognition. Windows Dictation rejected speech below its confidence threshold. Whisper sometimes missed the speech or transcribed “Open Notepad” as “Open not pad.” Those failures reached recognition, independently of Agy.
- The buffered worker launched Python after recording and initialized Whisper per request. Reproducing the old path with fixtures took 3.54–4.13 seconds using Automatic and 4.04–4.58 seconds when Windows Dictation failed and fell back to Whisper.
- In a speaker-to-microphone test during development, an initial 320 ms pre-roll omitted the quiet word “Open.” Push-to-talk now feeds all captured packets, and hands-free recognition includes up to 1.2 seconds of audio before the voice activity detector activates. For push-to-talk, a real partial transcript plus a measured audio signal can also arm the endpoint if the microphone level is below the normal RMS threshold.

The current app captures 24 kHz mono PCM16 with shared-mode WASAPI. Sherpa resamples to the model's 16 kHz features. A bounded channel carries live audio to a persistent recognition worker. Partial hypotheses appear in diagnostics, and only the final transcript reaches the command router. The legacy Python worker is used for explicitly selected buffered engines and fallback. The app keeps one streaming ASR model loaded at a time. Speech generation and playback use separate workers and a bounded sentence queue. The brain still controls the delivery of `say` events, so Kokoro starts on the first available sentence of a delivered reply. Agy's unfinished response tokens are unavailable to the speech worker.

## Runtime and models

| Component | Selected Windows option | License and model details |
| --- | --- | --- |
| Runtime | Sherpa-ONNX 2.0.4, ONNX Runtime CPU, Windows x64 | Apache 2.0 C API and Rust layouts. [Runtime release](https://github.com/k2-fsa/sherpa-onnx/releases/tag/v2.0.4) |
| English STT | Streaming Zipformer 2023-06-26, INT8 encoder, decoder and joiner | Apache 2.0. [Model card](https://huggingface.co/csukuangfj/sherpa-onnx-streaming-zipformer-en-2023-06-26) |
| Multilingual STT | Nemotron 3.5 Streaming 600M, 160 ms chunk, INT8 ONNX | Optional. Automatic prefers this model when installed. Hindi is supported by the checkpoint. [NVIDIA model card and OpenMDW 1.1 terms](https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b) |
| Wake detector | Sherpa GigaSpeech Zipformer KWS 3.3M, INT8 | Apache 2.0. Uses BPE tokens for “Hey JARVIS.” [Keyword spotting models and tuning](https://k2-fsa.github.io/sherpa/onnx/kws/pretrained_models/) |
| Speech output | Kokoro 82M v1.0 INT8, British English lexicon, `bm_george` or `bm_lewis` | Apache 2.0 model. George is the default. [Model card](https://huggingface.co/hexgrad/Kokoro-82M) · [Voice IDs and samples](https://k2-fsa.github.io/sherpa/onnx/tts/all/Chinese-English/kokoro-multi-lang-v1_0.html) |

### Alternatives reviewed

- **A — Parakeet-rs** has Rust streaming bindings for Parakeet Realtime EOU and Nemotron. The library uses MIT terms and model licenses are separate. The 120M EOU model is English and uses NVIDIA's Open Model License. Parakeet TDT V3 is a buffered option in the existing app. [Parakeet-rs](https://github.com/altunenes/parakeet-rs) · [120M EOU card](https://huggingface.co/nvidia/parakeet_realtime_eou_120m-v1)
- **B — Sherpa-ONNX** supplies Windows CPU DLLs for both measured streaming recognizers, wake spotting and Kokoro. It fits the existing WASAPI capture and keeps the speech setup independent of Python.
- **C — Dropbox nSpeech** provides Rust inference, Moonshine V2 streaming and Kokoro with Windows D3D12 kernels. Its documented CPU build path is Linux/x86. nSpeech code is Apache 2.0 with separate model terms. The Windows GPU setup and hardware fallback would need separate qualification. [nSpeech](https://github.com/dropbox/nspeech)
- **NeMo, Moonshine, Whisper.cpp** were reviewed as model/export tooling and alternative runtimes. NeMo's Python training stack is unnecessary for the shipped ONNX exports. Moonshine V2 provides Windows streaming and MIT weights for its current models with documented legacy exceptions. Whisper.cpp has Windows builds and MIT terms. The old buffered Whisper path remains the baseline. [NeMo Speech](https://github.com/NVIDIA-NeMo/Speech) · [Moonshine](https://github.com/moonshine-ai/moonshine) · [Whisper.cpp](https://github.com/ggml-org/whisper.cpp)
- **Kokoro ONNX, Supertonic, Piper, Pocket TTS** provide alternative local synthesis. Kokoro ONNX's separate Python wrapper adds packaging overhead. Supertonic's archive documents MIT samples and OpenRAIL-M weights. Piper's GPL project has separately licensed voices. Pocket TTS has an MIT project and a small CPU model. Only the two Kokoro voices were benchmarked. [Kokoro ONNX](https://github.com/thewh1teagle/kokoro-onnx) · [Supertonic](https://github.com/supertone-inc/supertonic) · [Piper](https://github.com/OHF-Voice/piper1-gpl) · [Pocket TTS](https://github.com/kyutai-labs/pocket-tts)
- **Silero, openWakeWord, DeepFilterNet, WebRTC, CPAL and Rodio** offer alternatives for audio processing. The current implementation keeps the existing RMS endpointing, adds an optional 75 Hz rumble filter, and uses WASAPI for both endpoints. Sherpa KWS avoids relying on openWakeWord's pre-trained weights, which have noncommercial terms. WebRTC AEC would require aligning device render and capture clocks and testing it across speakers and microphones. [Silero VAD](https://github.com/snakers4/silero-vad) · [openWakeWord](https://github.com/dscripka/openWakeWord) · [DeepFilterNet](https://github.com/Rikorose/DeepFilterNet) · [WebRTC bindings](https://github.com/tonarino/webrtc-audio-processing) · [CPAL](https://github.com/RustAudio/cpal) · [Rodio](https://github.com/RustAudio/rodio)

## Measurements

Measurements used the Core Ultra 5 225H, 14 logical CPUs, Intel Arc 130T and 15.37 GiB of visible RAM. All speech model work used the CPU. Windows exposed no per-process GPU counters for Freefall during the wake soak. GPU and VRAM use during screen capture or rendering were not measured. Figures below are individual runs or small-sample ranges.

| Measurement | Old path | New path |
| --- | --- | --- |
| File STT, full request | Whisper Small 3.54–4.13 s from Python spawn to final text | Zipformer 44–155 ms compute. Nemotron 397–1,246 ms compute. Audio was fed in 100 ms chunks without real-time sleeps |
| Streaming first nonempty hypothesis | Buffered until recording ended | Zipformer 500–800 ms of test audio and Nemotron 600–1,100 ms. Short “Stop” was finalized without a partial |
| Final STT compute after last test chunk | Included in whole-request time | Zipformer about 27–41 ms and Nemotron about 276–313 ms |
| Warm first audio submitted | SAPI acknowledgment by the UI in 112 ms. Audible onset was unmeasured | Kokoro 1.15–1.56 s to first WASAPI buffer on the real output device |
| TTS synthesis | SAPI asynchronously accepted the utterance | Warm “Good evening” generated in 1.00–1.01 s for either British voice, with 1.02–1.17 s of valid 24 kHz PCM |
| Model initialization | Repeated per Whisper worker. Isolated model load unmeasured | Zipformer 2.18–2.41 s, Nemotron about 2.04 s in isolation and 2.95 s while warming the app, Kokoro 1.38 s in isolation and 2.49 s when warming alongside the app |
| Desktop idle app | 59.9 MiB working set, 23.6 MiB private, 0% CPU measured over 3 seconds | 983.7 MiB working set, 987.5 MiB private, 0% CPU measured over 4 seconds with Nemotron and Kokoro resident |
| Recognition accuracy | Whisper got the three spoken English fixtures under case and punctuation normalization | Nemotron got the standard-speed command, “Stop” and the Notepad clip. It missed several words in the fast command. Zipformer correctly got “Stop” and produced “Open Note Pad.” Both returned empty text for silence |
| Local voice-to-action | No comparable verified dispatch sample | Repeated Realtek speaker → Intel mic “Open Notepad” trials with an unavailable AI provider. Across passing trials, final recognition took 297–446 ms, recording end → dispatch took 379–576 ms, and transcript → dispatch took 33–73 ms. |
| Wake detection | No dedicated detector | Detected the synthesized “Hey JARVIS” fixture and a separate wake-and-command test through the device speakers and mic. Rejected the synthesized Notepad command and silence in fixture tests |
| Wake-mode runtime | No baseline | Responded through five listening cycles over a 65 s smoke test. One 7 s sample used 0.64% CPU across the 14 logical cores. Working set at the end was 1,151.9 MiB and its process peak was 1,152.1 MiB |
| Timeout frequency | Historical listening watchdog failure and later no-match failures | A development trial missed the automatic endpoint when the recognizer had words below the normal RMS onset threshold. The corrected build completed both repeat commands and the wake follow-up. No statistically useful failure rate is established |

Live app checks also verified nonzero 24 kHz microphone PCM, two consecutive local commands with an unavailable AI provider, WASAPI playback completion, cancellation and a fresh microphone stream after interruption. A separate Agy diagnostic returned successfully. The acoustic input was played from a synthesized file through the physical speakers and captured by the physical microphone array. The wake follow-up opened Notepad with the AI provider unavailable. It did not use a person speaking into the microphone.

The two Sherpa STT models were run on the same hardware and fixtures. Parakeet-rs and nSpeech were reviewed through their documentation. No comparable hardware results are available for those runtimes. The streaming partials and Kokoro first audio missed the requested latency targets in these samples.

## Time budgets

| Stage | Budget and recovery |
| --- | --- |
| Microphone and endpoint | 8 s UI initialization backstop. Capture reports 3 s without packets as a device failure. The idle wait is 30 s or 8 s after a wake. A recording is capped at 45 s. Trailing silence is adjustable, with a 550 ms default and a 250–3,000 ms range |
| Final streaming STT | 4 s from submitting the endpoint. An overrun invalidates the stream. Push-to-talk can try the legacy recognizer using its retained PCM. Hands-free sessions reopen independently |
| WASAPI output | 2 s with no output progress. The TTS diagnostics request has a 30 s UI backstop. Cancellation clears pending speech and drops native playback |
| AI provider | Agy keeps its existing separate initialization, first-response, stream-idle and total-turn budgets. A provider failure leaves the local command path available |

## Reproduce and extend the tests

- Run the Rust Windows library tests with `cargo test --locked --manifest-path clients/Cargo.toml -p freefall-windows --lib`. Run the Python diagnostics regression tests with `python -m pytest -q tests/test_windows_voice_worker.py tests/test_windows_speech.py tests/test_agy_timeouts.py`.
- The ignored Rust `speech_pack_benchmark` test runs real inference against an installed pack. Set `FREEFALL_SPEECH_FIXTURES` to a folder containing mono 24 kHz little-endian PCM16 files named `en_open_type.pcm`, `en_fast.pcm`, `en_stop.pcm`, `silence.pcm`, `notepad.pcm`, and `wake.pcm`. The first four come from matching WAV files in `tests/fixtures/voice`. Normalize them with `freefall.audio.sources.resample`. Generate the last two from offline Windows speech using “Open Notepad” and “Hey JARVIS, open Notepad.” Then run `cargo test --locked --manifest-path clients/Cargo.toml -p freefall-windows --lib speech_pack_benchmark -- --ignored --nocapture`.
- To measure end-of-speech to Windows dispatch in a live test, compare the `recording_ended` and `executing` timestamps under the same request ID in `%LOCALAPPDATA%\Freefall\telemetry.jsonl`. The automatic endpoint includes the configured trailing silence. `final_stt_ms` measures final in-process recognition after the endpoint. The log keeps diagnostic metadata and no PCM.
- For manual acceptance, speak several commands in your normal voice, including a longer request, Indian English, Hindi and Hinglish. Check each final transcript, its action, and whether the next request recovers. Repeat with a Bluetooth or USB microphone, disconnect it during capture, reconnect and confirm that samples resume. Listen to each Kokoro voice at the chosen output and check whether you hear unwanted gaps or dropped words. Leave wake mode running over a longer session to assess false triggers and resource use.

## Alignment with planned A.R.G.U.S. scope (Phases 2–8)

The measurements and behavior above describe the **current implemented baseline**. For the canonical planned roadmap, latency budgets, and safety rules, see the [A.R.G.U.S. Windows Master Engineering Blueprint & Roadmap](windows-roadmap.md). Key voice-related changes planned (not yet implemented):

- **Telemetry scrubbing (Phase 2):** `%LOCALAPPDATA%\Freefall\telemetry.jsonl` must never store spoken transcripts, commands, or reply text. Diagnostics will switch to an allowlist of request IDs, stage markers, elapsed times, and outcome codes before any CI upload.
- **Voice latency & streaming audio (Phase 3):** The default 550 ms trailing silence alone exceeds the `< 500 ms` simple-command target (`T5 - T0`), and `Client::pump` in `clients/core/src/session.rs` currently drops incoming `Incoming::Binary(_)` audio frames. Phase 3 streams bounded WASAPI PCM chunks directly to persistent Tier 2 adapters (`live/gemini.py`, `live/openai.py`) while keeping offline Sherpa-ONNX recognition and instant `< 200 ms` local Stop available.
- **3-tier routing & `--doctor` (Phase 3):** Lightweight audio (Zipformer STT) and instant Rust commands (`jarvis.rs` math/media/app launch) run locally in Tier 1; local Ollama vision models are excluded from the main loop on 16 GB iGPU laptops. A built-in `--doctor` check (and Settings button) will verify microphone, STT engine, GPU/CPU, CLI binaries, API connectivity, and sign-in status.
- **Wake word, barge-in & human acceptance (Phases 7–8):** Transition from `"Hey JARVIS"` to `"Hey Argus"` / `"Argus"` (tuning false-positive rate), spoken Stop/barge-in, Indian English, Hindi, Hinglish, quiet speech, background noise, and YouTube seek workflows remain **UNVERIFIED** until tested by a human on real hardware.

Historical rollback checkpoint `codex/voice-before-overhaul` (`9623b1b`) remains archived on the backup fork `harshwardhan1507/freefall`.
