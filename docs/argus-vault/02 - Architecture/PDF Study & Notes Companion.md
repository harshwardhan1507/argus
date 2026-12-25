---
title: PDF Study & Notes Companion
tags:
  - argus
  - pdf
  - pymupdf
  - notes
  - study
status: planned
phase: Week 4 / Phase 8
updated: 2026-12-25
---

# PDF Study & Notes Companion

## Goal
When reading a PDF on Windows, saying *"Argus, summarize this PDF, underline the key points, and make bullet notes side by side"* produces:
1. Real, standard PDF underlines/highlights inside the document.
2. Clean, editable bullet-point Markdown notes docked on the right edge of the screen.

---

## Architecture (Never Drag-Select With the Mouse)

Dragging a mouse pointer across PDF viewers breaks across zoom levels, scrolling, and multi-column layouts. Instead, A.R.G.U.S. performs **programmatic PDF annotation**:

1. **Detect Open PDF:** Identify the active PDF file path from the foreground window/recent handles (or user-dropped file).
2. **Extract & Summarize:** Extract page text in Python and send chunks to Tier 2 (Fast Free API) to return:
   - Exact verbatim key sentences/phrases to underline.
   - Structured bullet-point summary notes with page references (`p. 4`).
3. **Annotate With PyMuPDF (`fitz`):**
   - Locate exact bounding quads via `page.search_for(quote, quads=True)`.
   - Apply real PDF annotations via `page.add_underline_annot(quads)` or `page.add_highlight_annot(quads)`.
   - **File-Lock Safety:** Always save to a sibling copy first (e.g., `lecture_annotated.pdf`) so an open file lock in Edge or Adobe Acrobat is never corrupted, then offer to open/reload the annotated copy.
4. **Docked Markdown Notes Drawer:**
   - Slide out the right-edge obsidian-glass drawer (`~340 px` wide) from the [[Right-Edge Floating Dock (Isle Theme)]].
   - Store notes as plain `.md` files in a user-chosen local folder (compatible with Obsidian, Zed, and Notepad).

---

> [!warning] License Note (MIT vs. AGPL-3.0)
> PyMuPDF (`fitz`) is licensed under **AGPL-3.0** unless commercially licensed, while A.R.G.U.S. is **MIT**. Fine for local personal experimentation; review license compatibility (or keep it an optional user-installed plugin) before bundling inside any public MSI release.

## Related Notes
- [[Right-Edge Floating Dock (Isle Theme)]]
- [[Target Workflows & Use Cases]]
- [[1-Month (4-Week) Sprint Plan]]
