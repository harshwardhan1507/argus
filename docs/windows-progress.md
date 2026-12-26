# ARGUS Windows progress log

Last verified December 26, 2026. All times are UTC. See the [Windows roadmap](windows-roadmap.md) for planned scope and acceptance criteria.

## Landed on `main`

| When (UTC) | Work | Result |
| --- | --- | --- |
| Dec 25, 16:26 | Standalone ARGUS repository (`6bc03a4`) | Established the ARGUS `main` baseline from the Freefall v0.3.1 merge. |
| Dec 26, 08:33 | Windows-only foundation and installed-app smoke repair ([PR #4](https://github.com/harshwardhan1507/argus/pull/4), `f01216e`) | Focused the repository on Windows. Updated the smoke test to exercise the current desktop UI. The installed shortcut, offline Dry-run demo, Stop, and recovery passed. [Desktop smoke](https://github.com/harshwardhan1507/argus/actions/runs/51919538551) · [CI retry](https://github.com/harshwardhan1507/argus/actions/runs/51919538522) |
| Dec 26, 08:37 | Faster PR checks ([PR #6](https://github.com/harshwardhan1507/argus/pull/6), `75e2810`) | Code PRs run fast lint, protocol changes trigger schema validation, and docs-only PRs skip those checks. Full Windows suites run on `main` and on demand. The MSI smoke test is on demand. |
| Dec 26 | Windows product rebrand ([PR #7](https://github.com/harshwardhan1507/argus/pull/7), `cdf07d5`) & leftover test refs ([PR #10](https://github.com/harshwardhan1507/argus/pull/10), `51bff8e`) | Renamed shipped Windows executables, installed command, MSI (`ARGUS-windows-x64.msi`), shortcuts, WiX `UpgradeCode`, `%APPDATA%\ARGUS\app.txt` (with fallback), and Credential Manager prefix to ARGUS. |
| Dec 26 | Phase 2 Windows reliability and telemetry privacy ([PR #8](https://github.com/harshwardhan1507/argus/pull/8), `eaf8261`) | Quiet tray startup, `Ctrl+Shift+Space`, `< 200 ms` local Stop cancellation (33 ms observed in smoke run), and scrubbed metadata-only telemetry. |
| Dec 26 | Obsidian vault & roadmap docs ([PR #9](https://github.com/harshwardhan1507/argus/pull/9), `40ff671`) | Added `docs/argus-vault/` and Windows roadmap/progress logs. |
| Dec 26 | Phase 3 auto-router ([PR #11](https://github.com/harshwardhan1507/argus/pull/11), `bc72113`) | Added `--doctor` diagnostics (`clients/windows/src/doctor.rs`), NVIDIA NIM (`nvidia:<model>`) Tier 2 routing (`config.py`, `providers/__init__.py`, `router.rs`, `app.rs`), and unit tests. |
| Dec 26 | Phase 4 background targeting & UIA ([PR #12](https://github.com/harshwardhan1507/argus/pull/12), `1216be4`) | Fixed `resolve_target` / `no_target_app` background targeting, added newest-frame-only capture with `FrameStats`/`FrameSlot` and vault blackout tests, and local-first numbered UIA controls (`uia.rs`, `win/ax.rs`). |
| Dec 26 | Maintenance & dependency PRs ([PR #5](https://github.com/harshwardhan1507/argus/pull/5), `6b8cf40`; [PR #2](https://github.com/harshwardhan1507/argus/pull/2), `f4efd05`) | Merged Cargo and GitHub Actions SHA bumps. Closed stale Python bump PR #3 without merging. |

## Open work (Phase 5 — `phase5/cursor-and-dpi`)

- **Fulfilled (code, review approved, unit tests passing):**
  - Click-through `WS_EX_TRANSPARENT` spring cursor (`FreefallArrow`) in [win/app.rs](../clients/windows/src/win/app.rs), replacing the hard-coded `(500.0, 500.0)` init with live `GetCursorPos`. Action execution remains decoupled from `TIMER_ARROW_ANIM`.
  - Clamped `window_ack_point` for scaled/compact rects plus endpoint convergence, mid-flight retarget continuity, and `reduced_motion` tests in [motion.rs](../clients/windows/src/motion.rs).
  - OS-neutral numbered control badge layout library in [badges.rs](../clients/windows/src/badges.rs) (DPI scaling, 4-edge viewport clamping, right-then-down collision avoidance, `hit_test`).
  - Multi-DPI (`BASE_DPI = 96`, `dpi_scale`, `logical_to_physical`, `physical_to_logical`) and mixed-DPI dual-monitor (incl. negative origin `x = -1920`) round-trip tests in [frame.rs](../clients/windows/src/frame.rs).
  - Fixed `windows-strings 0.101.0` `BSTR` `Display` removal across [win/ax.rs](../clients/windows/src/win/ax.rs), [win/ground.rs](../clients/windows/src/win/ground.rs), and [win/input.rs](../clients/windows/src/win/input.rs) using `String::from_utf16_lossy`.
  - Local verification: `cargo fmt --all` clean; `cargo test --locked -p freefall-windows --lib --tests` passed **164 lib (1 ignored)** + **2 `brain_connection_hint`** + **2 `brain_platform`** + **8 `e2e_windows`**.
- **Remaining (integration & live-hardware verification — UNVERIFIED):**
  - Wire `badges::layout_badges` into GDI `ink_proc` (or Phase 6 overlay) so numbered badges render live on screen.
  - Real-hardware manual QA on 100% / 125% / 150% and mixed-DPI multi-monitor desktops verifying click-through behavior, cursor glide targets, and click accuracy.

Phase 6 (right-edge floating dock, 5-tab WebView2 settings UI, `WDA_EXCLUDEFROMCAPTURE`, `PostWebMessageAsJson`, and `win/app.rs` modularization) is next after Phase 5 merges and UI mockups are approved.
