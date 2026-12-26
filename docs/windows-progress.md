# ARGUS Windows progress log

Last verified December 26, 2026. All times are UTC. See the [Windows roadmap](windows-roadmap.md) for planned scope and acceptance criteria.

## Landed on `main`

| When (UTC) | Work | Result |
| --- | --- | --- |
| Dec 25, 16:26 | Standalone ARGUS repository (`6bc03a4`) | Established the ARGUS `main` baseline from the Freefall v0.3.1 merge. |
| Dec 26, 08:33 | Windows-only foundation and installed-app smoke repair ([PR #4](https://github.com/harshwardhan1507/argus/pull/4), `f01216e`) | Focused the repository on Windows. Updated the smoke test to exercise the current desktop UI. The installed shortcut, offline Dry-run demo, Stop, and recovery passed. The Windows Python retry also passed after merge. [Desktop smoke](https://github.com/harshwardhan1507/argus/actions/runs/51919538551) · [CI retry](https://github.com/harshwardhan1507/argus/actions/runs/51919538522) |
| Dec 26, 08:37 | Faster PR checks ([PR #6](https://github.com/harshwardhan1507/argus/pull/6), `75e2810`) | Code PRs run fast lint, protocol changes trigger schema validation, and docs-only PRs skip those checks. Full Windows suites run on `main` and on demand. The MSI smoke test is on demand. |

## Open work

| When (UTC) | Work | Verification and status |
| --- | --- | --- |
| Dec 26, 08:43 | Windows product rebrand ([PR #7](https://github.com/harshwardhan1507/argus/pull/7)) | Open for review. Updates the Windows executables, installed command, installer, shortcuts, and visible branding to ARGUS. Lint passed on `629c4d5`. The [MSI smoke run](https://github.com/harshwardhan1507/argus/actions/runs/51923430377) passed on the earlier commit `e86d058`. |
| Dec 26, 08:43 | Phase 2 Windows reliability and telemetry privacy ([PR #8](https://github.com/harshwardhan1507/argus/pull/8)) | Draft at `987ad66`. Implements quiet tray startup, preferred `Ctrl+Shift+Space`, local Stop cancellation and held-input release, and a metadata-only format for new telemetry entries. Lint and 207 local Rust tests passed. The [installed Windows smoke run](https://github.com/harshwardhan1507/argus/actions/runs/51923491209) passed by 08:48 UTC. It verified quiet launch, hotkey registration, the offline demo, Stop and recovery, and install/uninstall. The observed Stop status latency was 33 ms. |

Phase 3, the three-tier request router, is planned to start after Phase 2 lands.
