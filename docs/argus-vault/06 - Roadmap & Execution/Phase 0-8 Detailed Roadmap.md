---
title: Phase 0-8 Detailed Roadmap
tags:
  - argus
  - roadmap
  - phases
status: active
updated: 2026-12-25
---

# Phase 0–8 Detailed Engineering Roadmap

| Phase | Scope | Status |
| :--- | :--- | :--- |
| **Phase 0** | Read-only audit: architecture, UI, voice, CI, MSI, latency, bugs | **Completed (Dec 25, 2026)** |
| **Phase 1** | Merged `upstream/main` (`3d37d8b`) onto `67ae321`, transferred cleanly to standalone `harshwardhan1507/argus` (`main`, `6bc03a4`) with updated CI triggers | **Complete (Dec 25, 2026)** |
| **Phase 2** | Fix packaged `fake:demo` timeout root cause + stage logs, update `check-desktop.ps1`, scrub `telemetry.jsonl`, unify Stop (`< 200 ms`), quiet startup (no Edge popup) | **Next (Pending Approval)** |
| **Phase 3** | 3-Tier Auto-Router (Rust `jarvis.rs` local math/media/dynamic apps + NVIDIA NIM / Gemini Live streaming + 3-min warm `agy` CLI), fix `Client::pump` & `Client::open`, T0–T7 timings, `"2 + 2"` & `"write 123"` gates | Pending |
| **Phase 4** | Fix `resolve_target` Background targeting, newest-frame screen pipeline, local-first `win/ax.rs` numbered UIA controls | Pending |
| **Phase 5** | Fully click-through spring cursor (`motion.rs`), remove predefined corner sweep, numbered badges, 100/125/150% DPI & multi-monitor check | Pending |
| **Phase 6** | Mockup first → Right-edge floating dot/hover pill + 5-tab Raycast/iOS WebView2 Settings UI (`PostWebMessageAsJson`, `WDA_EXCLUDEFROMCAPTURE`, `WS_EX_NOACTIVATE`), modularize `win/app.rs` | Pending |
| **Phase 7** | Production `Freefall-windows-x64.msi`, optional secret-gated code-signing workflow, clean-install & human voice acceptance checklist | Pending |
| **Phase 8** | MCP Client connectors (GitHub, Google Calendar, Gmail) + PyMuPDF PDF underline/highlight & docked Markdown Notes drawer | Pending (Weeks 3–4) |

---

## Related Notes
- [[1-Month (4-Week) Sprint Plan]]
- [[Persistent Agent Master Prompt]]
