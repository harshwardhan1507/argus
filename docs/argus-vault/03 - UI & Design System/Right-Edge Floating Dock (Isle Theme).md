---
title: Right-Edge Floating Dock (Isle Theme)
tags:
  - argus
  - ui
  - design-system
  - isle
  - webview2
status: locked-design
phase: Phase 6
updated: 2026-12-25
---

# Right-Edge Floating Dock (Isle-Inspired Design System)

> [!info] Why Right-Edge Instead of Top Center
> The top-center bezel is already occupied by **`zickrian/isle`** (Isle Notch). Docking A.R.G.U.S. on the **right edge** keeps Isle Notch untouched, avoids blocking browser tabs/title bars, and provides a natural anchor for the slide-out **PDF Notes drawer**.

---

## Visual Theme Tokens (Extracted From `zickrian/isle`)

| Token | Specification |
| :--- | :--- |
| **Theme Modes** | **Black** · **Glass** (blurred background + smoke-opacity slider) · **Clear Glass** |
| **Primary Surface** | `rgba(12, 12, 16, 0.82)` + `backdrop-filter: blur(28px) saturate(160%)` |
| **Hairline Border** | `1px solid rgba(255, 255, 255, 0.24)` |
| **Inner Bento Cards** | `rgba(255, 255, 255, 0.05)` fill + `1px solid rgba(255, 255, 255, 0.08)` border + `14px` radius |
| **Typography** | `Inter` / `Segoe UI Variable` · `#FFFFFF` primary · `rgba(255, 255, 255, 0.58)` secondary · `tabular-nums` |
| **State Accents** | Idle: White · Listening: `#38BDF8` (cyan) · AI Working: `#A78BFA` (violet) · Stop/Danger: `#EF4444` (red) · Done: `#22C55E` (green) |
| **Motion Curve** | Spring-damped morphing (`220–260 ms`, `cubic-bezier(0.22, 1, 0.36, 1)`) |

---

## 5 Morphing States

```mermaid
stateDiagram-v2
    [*] --> IdleDot: Quiet Startup (No Settings Popup)
    IdleDot --> HoverPill: Pointer Hover (Handles mid-collapse re-entry)
    HoverPill --> IdleDot: Mouse Leave (~300 ms debounce)
    IdleDot --> ActiveVoice: Ctrl+Shift+Space / Wake Word "Argus"
    HoverPill --> FlyoutPanel: Click Icon (Calendar / Gmail / GitHub / Notes / Settings)
    ActiveVoice --> FlyoutPanel: Structured Briefing / Notes Result
    ActiveVoice --> SafetyCard: Send / Delete / Purchase / Credential Gate
    SafetyCard --> ActiveVoice: Enter (Approve)
    SafetyCard --> IdleDot: Esc (Deny / Stop)
    FlyoutPanel --> IdleDot: Esc / Click Outside
```

1. **Idle Dot (`28 × 28 px`):** Circular obsidian-glass orb tucked `8 px` from the right edge (vertically draggable). **Startup state**—no Edge Settings popup on launch. Auto-hides with click-through during fullscreen video/games.
2. **Hover Vertical Pill (`48 × 240 px`, `24 px` radius):** Smoothly stretches vertically on hover into a minimalist icon stack: **Voice/Ask · Calendar · Gmail · GitHub · PDF Notes · Activity · Settings (bottom)**. Must handle pointer re-entry mid-collapse cleanly (Isle Windows hover fix).
3. **Active Voice / Agent Strip:** Triggered by `Ctrl+Shift+Space` or `"Argus"`. Displays live waveform, streaming transcript, instant Tier 1 answers (`= 4`, `Opened Zed`), active tier badge (`Fast API` / `CLI`), and a red **Stop (`Esc×2`)** pill.
4. **Flyout Control Panel (`360 × 440 px`):** Slides left from the vertical pill with an `8 px` gap. Hosts Morning Briefing / Calendar / Gmail / GitHub cards, the docked **PDF Markdown Notes drawer**, and [[Raycast-iOS Settings UI]].
5. **Safety Confirmation Card (`320 × 120 px`):** Amber/red hairline glow, clear action summary, and **`Cancel (Esc)`** / **`Approve (Enter)`** buttons.

---

## Windows / WebView2 Engineering Requirements
- **Zero-Frame-At-Rest Spring Clock:** Tick animations on the display frame clock *only while moving* (`0 fps` & `0% CPU` when closed; trim memory on Windows when idle).
- **Tight Dynamic HWND Sizing:** Resize the native Win32 host window tightly to the active state (`28 × 28` when idle) so transparent WebView2 areas never block right-edge scrollbars in Chrome, Zed, or Notepad.
- **No Focus Stealing:** Use `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` for dot/pill/toasts; only activate focus when clicking a text input.
- **Capture Exclusion:** Call `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` so screen capture and screen shares never see the dock or private cards.
- **Push Events Only:** Replace `settings_ui.rs`'s 350 ms HTTP polling with `WebView2::PostWebMessageAsJson`.

---

## Related Notes
- [[Raycast-iOS Settings UI]]
- [[Click-Through Spring Cursor]]
- [[PDF Study & Notes Companion]]
