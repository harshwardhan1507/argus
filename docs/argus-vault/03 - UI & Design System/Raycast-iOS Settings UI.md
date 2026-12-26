---
title: Raycast-iOS Settings UI
tags:
  - argus
  - settings
  - ui
  - raycast
  - webview2
status: planned
phase: Phase 6
updated: 2026-12-25
---

# Raycast / iOS-Style Settings UI

Replaces the legacy monolithic `settings_ui.rs` (separate Edge `--app` window + 350 ms HTTP polling) with an embedded **WebView2** interface featuring **instant-apply controls** (no "Save" button needed) and grouped dark-glass cards inspired by Raycast and `zickrian/isle`.

> [!note] Mockup Gate
> An interactive HTML/visual mockup of the **Right-Edge Dot → Hover Pill → 5-Tab Settings UI** must be approved before wiring into `win/app.rs`.

---

## 5 Instant-Apply Tabs

| Tab | Controls & Grouped Cards |
| :--- | :--- |
| **1. General & Dock** | **Theme:** Black / Glass / Clear Glass + smoke-opacity slider · **Dock:** Right-edge vertical position, hover dwell delay (`ms`), auto-hide in fullscreen, quiet startup (dot + cursor only) · **Shortcuts:** Global trigger (`Ctrl+Shift+Space`) & panel shortcuts |
| **2. Assistant & Models** | **Live Orb & Cursor Preview:** Dot color/glow, spring cursor size & speed · **3-Tier Router:** Auto-detected CLIs (`agy`, Claude Code, Codex) + API keys (NVIDIA NIM, Gemini, OpenAI) stored in Windows Credential Manager, sign-in status badges, effort level (`low`/`medium`), and **3-minute warm keep-alive** toggle |
| **3. Voice** | Microphone device picker, STT engine (Zipformer / Nemotron), language (English / Hindi / Hinglish), wake word (`"Argus"`), TTS voice (Kokoro / SAPI), and one-click **`Run Diagnostics` (`--doctor`)** |
| **4. Modules & Pages** | Toggle switches + reorder controls for icons in the right-edge vertical pill (Voice, Calendar, Gmail, GitHub, PDF Notes, Activity) + MCP server connection status |
| **5. Privacy & Safety** | Non-bypassable confirmation overview (send, delete, purchase, credentials), opt-in screen/text reading toggles, password-manager blackout, hide dock during screen share, and one-click **Clear Conversation** |

---

## Related Notes
- [[Right-Edge Floating Dock (Isle Theme)]]
- [[Safety Gate & Privacy Contract]]
- [[Phase 0-8 Detailed Roadmap]]
