---
title: Target Workflows & Use Cases
tags:
  - argus
  - workflows
  - use-cases
status: locked
updated: 2026-12-25
---

# Target Workflows & Use Cases

These are the exact real-world scenarios A.R.G.U.S. must handle reliably on Windows.

---

## 1. Instant Local Utility Tasks (Tier 1 — Native Rust, `< 100–300 ms`)
Zero AI calls, zero network latency, zero "thinking" delay:
- **Dynamic App Launching:** *"Open Notepad"*, *"Open Spotify"*, *"Open Zed"*, *"Open File Explorer"* — resolved dynamically from Windows Start Menu `.lnk` shortcuts, App Paths registry, `PATH`, and built-ins (`explorer.exe`).
- **Quick Math & Conversions:** *"2 + 2"*, percentages, unit conversions — computed locally via Rust (`fend-core` / `evalexpr`) and flashed briefly (`= 4`) on the right-edge pill without stealing focus.
- **Media Controls:** *"Play"*, *"Pause"*, *"Stop"*, *"Skip"* / *"Next track"* — native `SendInput` (`VK_MEDIA_PLAY_PAUSE`, `VK_MEDIA_NEXT_TRACK`, `VK_MEDIA_STOP`).
- **Screenshots:** *"Take a screenshot"* — instant capture via `win/capture.rs`.
- **Direct Dictation & File Opening:** *"Type 1, 2, 3"*, opening common local files/folders.

## 2. Interactive Screen & Browser Control (Tier 2 — Fast Free API, `~0.5–1.5 s`)
- **Chrome / YouTube Control:** *"Open this Chrome tab, find [video], play it, and fast forward to 1 minute 30 seconds."*
  - Uses local newest-frame capture + numbered UIA elements (`win/ax.rs`) → Fast Free API (NVIDIA NIM / Gemini Live) → native Rust click/keyboard seek (`< 50 ms`).
- **Writing & Reading in Active Apps:** *"Write 1, 2, 3 in Notepad"* or *"Read what's on this screen"* — binds properly to the foreground window in Background mode (fixing `win/app.rs` `resolve_target`).

## 3. Heavy Multi-Step Desktop Automation (Tier 3 — `agy` CLI, 3-Min Warm Keep-Alive)
- **Creative / Complex Tasks:** *"Open Paint and draw a house"*, multi-app workflows, deep code/file analysis, or fallback escalation when Tier 2 fails twice.
- Uses structured JSON output (`--json-schema` or `agy acp`) + `--effort low` (or `medium` when needed) so the floating spring cursor moves to real verified coordinates.

## 4. Daily Briefing & Personal Productivity Cards ([[MCP Client & Connectors]])
- **Google Calendar:** *"Argus, what's on my calendar today?"* → Official Google Calendar MCP → rounded glass flyout card.
- **Gmail:** *"Argus, check my emails and tell me what's going on."* → Gmail MCP → summarized glass list.
- **GitHub:** *"Argus, give me my recent GitHub tasks, assigned issues, or a brief summary."* → Official GitHub Remote MCP (`readonly` by default) → glass card with repo/issue links.

## 5. PDF Study & Notes Companion ([[PDF Study & Notes Companion]])
- **Active Reading:** *"Argus, summarize this PDF, underline the main points, and make bullet notes side by side."*
- Extracts text, identifies key lines, writes real PDF underline/highlight annotations via **PyMuPDF** (to a safe sibling copy `*_annotated.pdf`), and opens the docked right-edge **Markdown Notes drawer** with editable bullet points saved as local `.md` files.

---

## Related Notes
- [[00 - Home (MOC)]]
- [[3-Tier AI Auto-Router]]
- [[Real-Machine Test Findings]]
- [[Manual Hardware & Voice Acceptance Checklist]]
