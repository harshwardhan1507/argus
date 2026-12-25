---
title: MCP Client & Connectors
tags:
  - argus
  - mcp
  - github
  - google-calendar
  - gmail
status: planned
phase: Week 3 / Phase 6-8
updated: 2026-12-25
---

# MCP Client & Connectors

Instead of writing fragile browser-scraping scripts or custom OAuth/REST wrappers for every productivity app, **A.R.G.U.S.'s Python brain acts as an MCP Client** using the official **Python MCP SDK** (`modelcontextprotocol/python-sdk`).

> [!tip] Why MCP Client (Not MCP Server-Only)
> Running A.R.G.U.S. as an **MCP Client** keeps you inside A.R.G.U.S.'s own right-edge UI and voice loop while plugging into official, maintained MCP servers via a simple JSON config (`ListTools` → `CallTool`). This saves ~2 weeks of boilerplate in our 1-month sprint.

---

## Supported Transports
- **Local `stdio`** — for local filesystem, notes, or community MCP servers.
- **Remote `Streamable HTTP`** — for hosted official MCP endpoints (GitHub, Google Calendar).

---

## Initial Connector Stack

| Service | MCP Server | Default Scope / Safety | Example Voice Command |
| :--- | :--- | :--- | :--- |
| **GitHub** | Official Remote MCP (`https://api.githubcopilot.com/mcp/readonly` or full) | **Read-only by default** (PAT or OAuth) | *"Argus, what's the status of my projects?"* / *"Any GitHub issues assigned to me?"* |
| **Google Calendar** | Official Google Calendar MCP (`calendarmcp.googleapis.com`, **Personal Mode** in Google Cloud Console) | `calendar.events.readonly` first | *"Argus, good morning."* / *"What's on my calendar today?"* |
| **Gmail** | Community / Workspace Gmail MCP server | Read-only first; send strictly gated | *"Argus, check my emails and tell me what's going on."* |

---

## UX & Safety Integration
1. **Glass Flyout Rendering:** Structured JSON returned by MCP tools is summarized by Tier 2 (Fast Free API) and rendered as clean iOS-style glass rows inside the [[Right-Edge Floating Dock (Isle Theme)]] (title, timestamp/repo tag, one-click Open button).
2. **Code-Enforced Safety Gate:** Every MCP tool call routes through `src/freefall/safety/gate.py`. Any write/mutate action (sending an email, creating/deleting a calendar event, posting a GitHub comment) triggers the amber/red confirmation card (`Enter` to approve, `Esc` to deny).

---

## Related Notes
- [[Target Workflows & Use Cases]]
- [[Right-Edge Floating Dock (Isle Theme)]]
- [[Safety Gate & Privacy Contract]]
- [[1-Month (4-Week) Sprint Plan]]
