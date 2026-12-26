---
title: Screen Capture & UI Automation
tags:
  - argus
  - screen-capture
  - uia
  - windows
status: audited
phase: Phase 4
updated: 2026-12-25
---

# Screen Capture & UI Automation

## Existing Native Foundation
- **Capture (`win/capture.rs`):** Windows Graphics Capture (WGC) + Direct3D 11 + JPEG encoding. Already drains queued frames via `TryGetNextFrame` to keep only the **newest frame**.
- **UI Automation (`win/ax.rs`):** Microsoft UIA with `InvokePattern`, `ValuePattern`, and `TogglePattern`.
- **Input (`win/input.rs`):** Win32 window messages (Background mode) and `SendInput` (Drive/foreground mode).

---

## Critical Bugs & Phase 4 Upgrades

### 1. Fix Background-Mode Foreground Targeting Mismatch (Critical)
- **Bug:** Background mode expects to bind to the current foreground window when Private App is empty, **but `win/app.rs` (`resolve_target`) ignores the `_front` foreground-window argument**, leaving target empty. Then `win/input.rs` fails with `no_target_app`, and capture must never fall back to full-screen in restricted modes.
- **Fix:** Bind Background mode reliably to the active foreground HWND at request time, and enforce strict window-only capture in Private mode.

### 2. Local-First Active-Window Inspection + Numbered UIA Controls (Opensky Pattern)
- Before sending any screenshot to the cloud, query `win/ax.rs` locally on the active window.
- Assign compact **numbered IDs (`#1`, `#2`, `#3`...)** to clickable/editable UIA controls (`InvokePattern`, `ValuePattern`, `TogglePattern`) along with their exact bounding boxes.
- Send the lightweight numbered element list to Tier 2 / Tier 3 so the model responds with `click(element_id=12)` instead of guessing fragile raw `(x, y)` pixel coordinates across 100%/125%/150% DPI scaling.

### 3. Faster, Backlog-Free Frame Scheduling
- Current capture runs at `~1 fps` (`win/app.rs:692`).
- Upgrade to event-driven / newest-frame-only capture with **frame-age telemetry** and zero queue backlog.
- Preserve upstream v0.3.1 **password-manager blackout** (1Password, Bitwarden, KeePassXC) and **password-field detection** on every frame. *(Also note post-pin upstream [`98c9b94`](https://github.com/walidboulanouar/freefall/commit/98c9b94ebe03bff926fb18f60092273ea39835f6): Private mode can fail to mask a target vault covered by another app—review separately before using real data.)*

---

## Related Notes
- [[Click-Through Spring Cursor]]
- [[Safety Gate & Privacy Contract]]
- [[Phase 0 Repository & Codebase Audit]]
