---
title: Click-Through Spring Cursor
tags:
  - argus
  - cursor
  - motion
  - dpi
  - overlay
status: audited
phase: Phase 5
updated: 2026-12-25
---

# Click-Through Spring Cursor

## Current State (From Phase 0 Audit & Real-Machine Test)
- Existing code (`clients/windows/src/motion.rs`, `win/app.rs`) implements transparent layered windows, cubic Bézier motion, reduced-motion support, and Per-Monitor V2 DPI initialization.
- **Confirmed Bug (Real Machine):** The cursor currently sweeps upward in a predefined right-to-left top-corner path instead of moving to actual UI targets.
- **Confirmed Gap:** The main arrow currently intercepts mouse clicks (used to toggle listening) instead of being fully click-through.

---

## Phase 5 Engineering Requirements
1. **Fully Click-Through (`WS_EX_TRANSPARENT`):** Clicks must pass straight through the floating arrow to underlying apps; the listening toggle moves to the [[Right-Edge Floating Dock (Isle Theme)]] and `Ctrl+Shift+Space`.
2. **Real Coordinates Only:** Delete any hardcoded/fallback corner sweep. Drive `motion.rs` strictly from verified UIA element bounding boxes (`win/ax.rs`) or real action coordinates.
3. **Decoupled Spring Physics:** Upgrade `motion.rs` to smooth spring motion (`250–300 ms` visual glide) strictly decoupled from the `< 50 ms` tool-to-click execution path (`T5 - T3`).
4. **Numbered UIA Control Badges:** Render crisp numbered control badges (`#1`, `#2`, ...) on the click-through overlay when targeting UIA elements, excluded from capture (`WDA_EXCLUDEFROMCAPTURE`) when appropriate.
5. **DPI & Multi-Monitor Verification:** Verify pixel-exact alignment at **100%, 125%, and 150%** Windows display scaling and across multiple monitors.

---

## Related Notes
- [[Screen Capture & UI Automation]]
- [[Real-Machine Test Findings]]
- [[Latency Goals & T0-T7 Telemetry]]
