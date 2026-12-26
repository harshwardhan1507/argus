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

| Dec 26 | Phase 5 click-through cursor, badges & multi-DPI ([PR #13](https://github.com/harshwardhan1507/argus/pull/13), `b374ca2`) | Added `WS_EX_TRANSPARENT` to `FreefallArrow`, live `GetCursorPos` init, clamped `window_ack_point`, OS-neutral `badges.rs`, multi-DPI helpers/tests in `frame.rs`, and `windows-strings 0.101.0` `BSTR` fixes. Live GDI badge wire-up and real mixed-DPI QA remain **UNVERIFIED**. |

## Open work (Phase 6 — `phase6/right-edge-dock`)

- **Approved mockups:** Isle obsidian-glass right-edge dock (5 states), 5-tab Raycast/iOS Settings UI (`780×560`), and `1920×1080` pixel placement blueprint approved before coding.
- **Fulfilled (code, review approved after `120 ms` / `0.82` alignment, tests passing):**
  - OS-neutral `DockMachine` & DPI-scaled blueprint geometry in [dock.rs](../clients/windows/src/dock.rs) (`28×28`, `48×240`, `260×56`, `360×440`, `320×120`, `780×560`, `8 px` margin/gap, `12 px` taskbar clearance, `120 ms` dwell, `300 ms` leave debounce, mid-collapse re-entry, zero-frame-at-rest).
  - Win32 overlay host helpers in [win/dock_host.rs](../clients/windows/src/win/dock_host.rs) (`WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, `WDA_EXCLUDEFROMCAPTURE`, tight `SetWindowPos` resizing, and `DockEvent::to_json()` for `PostWebMessageAsJson`).
  - Self-contained Isle obsidian-glass UI assets in `clients/windows/ui/` ([argus-isle.css](../clients/windows/ui/argus-isle.css), [dock.html](../clients/windows/ui/dock.html), [settings.html](../clients/windows/ui/settings.html)) — zero external CDNs/fonts, zero `setInterval` polling, vault-only API key status flags.
- **Remaining (next PR / follow-up):**
  - Embed live WebView2 runtime (`wry` / `webview2-com`) with `DefaultBackgroundColor = 0` and wire `PostWebMessageAsJson` / `WebMessageReceived`.
  - Modularize `clients/windows/src/win/app.rs` (3,327 lines) into cohesive submodules and connect live events.

Phase 7 (MSI build, optional Authenticode signing, clean-install & human voice acceptance checklist) follows Phase 6.
