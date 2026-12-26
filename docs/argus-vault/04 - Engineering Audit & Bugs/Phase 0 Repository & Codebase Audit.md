---
title: Phase 0 Repository & Codebase Audit
tags:
  - argus
  - audit
  - phase-0
  - git
  - ci
status: complete
updated: 2026-12-25
---

# Phase 0 — Verified Repository & Codebase Audit

Completed read-only on **December 25, 2026** (historical pre-merge snapshot at `67ae321`).

> [!success] Post-Phase 1 & Standalone Repo Update
> Phase 1 (`upstream/main` `3d37d8b` merged onto `67ae321` → `7f4b77f`) and clean standalone transfer to [`harshwardhan1507/argus`](https://github.com/harshwardhan1507/argus) (`main`, `6bc03a4`) are now **complete**. Line numbers in the table below have been updated to durable **symbol names**. Original backup fork `harshwardhan1507/freefall` (`D:\Programming\Freefall-Windows`, Draft PR `#1310`) remains untouched.

---

## 1. Repository & Branch State

| Item | Verified Status |
| :--- | :--- |
| **Execution OS** | Microsoft Windows build 26300 (`D:\Programming\Freefall-Windows`) |
| **Fork (`origin`)** | `harshwardhan1507/freefall` |
| **Upstream (`upstream`)** | `walidboulanouar/freefall` |
| **Draft PR** | `#1310` (`windows/native-desktop-integration`) — Open, draft, merge conflicts |
| **Latest Fork Commit** | `67ae321` (27 commits ahead of upstream) |
| **Upstream `main`** | `3d37d8b` (25 commits behind upstream; ~22 files modified on both sides) |
| **`wip/voice-and-ui`** | Missing locally & on GitHub → will be created from `67ae321` in Phase 1 |
| **Working Directory** | Clean |

---

## 2. Exact File & Line-Number Findings

| File & Line | Audit Finding | Fix Phase |
| :--- | :--- | :--- |
| `clients/windows/src/win/app.rs` (~3,038 lines post-merge) | Monolithic coordination file (voice, lifecycle, UI, settings, routing, cancellation) | Phase 6 |
| `win/app.rs` (`append_telemetry`, `diagnostic_event`, `append_log`) & `fsm.rs` (`to_json`) | **Privacy leak:** `%LOCALAPPDATA%\Freefall\telemetry.jsonl` logs raw spoken transcripts/commands | Phase 2 |
| `clients/windows/src/app.rs` (550 ms default silence) | **550 ms** default end-of-speech silence threshold exceeds `< 500 ms` local budget | Phase 3 |
| `win/app.rs` (`resolve_target`) & `win/input.rs` (`no_target_app`) | **Background targeting mismatch:** ignores `_front` foreground window argument → `no_target_app` | Phase 4 |
| `clients/windows/src/win/app.rs` | Screen capture runs at `~1 fps` | Phase 4 |
| `win/app.rs` (`stop_request`, `TIMER_WATCHDOG`) & `session.rs` (`Client::run_queue`) | **Stop gap:** 250 ms UI watchdog + separate cancellation flag from shared Rust command queue | Phase 2 |
| `packaging/check-desktop.ps1` | **Smoke test incompatibility:** script expects legacy Win32 IDs `101–106` and status `"Stopped"`, while current UI uses `"Interrupted"` | Phase 2 |
| `clients/windows/src/win/app.rs` | Main floating arrow intercepts clicks instead of being click-through | Phase 5 |
| `clients/core/src/session.rs` (`Client::pump`) | Incoming `Incoming::Binary(_)` audio frames from live backend are ignored/dropped | Phase 3 |
| `session.rs` (`Client::open`) vs `jarvis.rs` (`launch`) | `open_app` works locally via `ShellExecuteW`, but lacks a unified executor in shared session | Phase 3 |
| `src/freefall/providers/agy.py` | Defaults to `agy:default`, writes temp JPEGs, historical warm follow-up ~2.9 s | Phase 3 |

---

## 3. GitHub Actions & MSI Audit
- `ci.yml` — Triggers on `main` & PRs, supports Windows runners & manual dispatch (viable for Phase 1).
- `windows-desktop-build.yml` — Updated during standalone repo transfer to trigger on `main`, `phase*/**`, `pull_request`, and `workflow_dispatch`.
- `release.yml` — Tag push only.
- **Historical MSI Failure (`50626173487`):** MSI built, installed, launched, and accepted first-use disclosure, then timed out at `"Starting the brain"` waiting for `fake:demo` completion. Phase 2 must add sanitized stage logs (`disclosure → worker resume → capture → brain receipt → provider response → UI completion`) and fix the root cause—not bump the timeout.

---

## Related Notes
- [[Real-Machine Test Findings]]
- [[GitHub Docs Sync & References]]
- [[Phase 0-8 Detailed Roadmap]]
