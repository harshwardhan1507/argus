---
title: Safety Gate & Privacy Contract
tags:
  - argus
  - safety
  - privacy
  - guardrails
status: non-negotiable
updated: 2026-12-25
---

# Safety Gate & Privacy Contract

## 1. App-Level Safety (Enforced in Code, Never Left to the LLM)
- **Non-Bypassable Confirmations:** Always prompt via the amber/red confirmation card (`Enter` to approve, `Esc` to deny) before:
  - Sending messages/emails (including Return in chat fields or second-send in one task)
  - Deleting files or data
  - Purchases, payments, or financial actions
  - Logins, signatures, or typing into password fields
  - Closing/quitting apps (`Alt+F4`, `Ctrl+W`, `Ctrl+Q`, `Ctrl+F4`)
- **Emergency Stop (`< 200 ms`):**
  - Strictly local (never waits for cloud round-trip).
  - Triggerable via `Esc×2`, Stop button, or voice `"Stop"`.
  - Must unify UI cancellation (`win/app.rs` `stop_request`) with the shared Rust command queue (`clients/core/src/session.rs` `Client::run_queue`), eliminate the 250 ms `TIMER_WATCHDOG`, release held keys/mouse buttons, and halt TTS playback.

## 2. Privacy Rules
- **Telemetry Scrubbing (Phase 2):** Strip raw spoken transcripts, commands, and user reply text from `%LOCALAPPDATA%\Freefall\telemetry.jsonl` (`win/app.rs` `append_telemetry`/`diagnostic_event`/`append_log`, `fsm.rs` `to_json`) before any CI artifact upload.
- **No Typed Text in Logs:** Record only character count and text category.
- **Password Manager Blackout:** Black out 1Password, Bitwarden, KeePassXC, etc. on every captured Windows frame. *(Note post-pin upstream [`98c9b94`](https://github.com/walidboulanouar/freefall/commit/98c9b94ebe03bff926fb18f60092273ea39835f6): Private mode can fail to mask a target vault covered by another app—keep real vaults closed until reviewed.)*
- **Screen-Share & Capture Exclusion:** Apply `WDA_EXCLUDEFROMCAPTURE` to the right-edge dock, flyout cards, and notes drawer.
- **On-Demand RAM-Only Audio:** Never write microphone audio to disk.
- **Secrets:** Store API keys strictly in **Windows Credential Manager**; never commit secrets or log tokens.

## 3. Git & Agent Engineering Guardrails
- **NEVER** force-push.
- **NEVER** delete branches.
- **NEVER** push to `upstream` (configured as `no_push`), or modify backup fork `harshwardhan1507/freefall`, `windows/native-desktop-integration`, or Draft PR `#1310` without explicit approval.
- **NEVER** call paid APIs without explicit permission.
- **NEVER** hijack the user's physical mouse, keyboard, mic, speakers, or screen during local automated tests without explicit permission.

---

## Related Notes
- [[Phase 0 Repository & Codebase Audit]]
- [[MCP Client & Connectors]]
- [[Persistent Agent Master Prompt]]
