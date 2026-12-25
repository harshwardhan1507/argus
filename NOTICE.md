# Third-Party Attribution & Notices

**A.R.G.U.S.** (*Autonomous Reasoning and General Utility System*) is a standalone Windows-first voice and screen AI assistant maintained at [`harshwardhan1507/argus`](https://github.com/harshwardhan1507/argus).

## Upstream Foundation

- **Project:** [walidboulanouar/freefall](https://github.com/walidboulanouar/freefall)
- **License:** MIT License (original copyright preserved in [`LICENSE`](LICENSE))
- **Merged Upstream Baseline:** `v0.3.1` (`3d37d8b`, December 2026), preserving Windows capture/UIA/input backends, password-manager blackout, password-field detection, PowerShell/shell obfuscation blocking, non-bypassable confirmations, and Hinglish safety triggers.
- **Historical Windows Integration:** Built on top of the native Windows client work contributed via upstream PR #930 and fork checkpoint `67ae321`.

## Design & Architecture Inspiration

- **[zickrian/isle](https://github.com/zickrian/isle):** Right-edge glass aesthetic, spring animation pacing, CLI auto-discovery, and 3-minute warm keep-alive lifecycle patterns.
- **[saadkamal/opensky](https://github.com/saadkamal/opensky):** Local-first active-window inspection, numbered UI Automation control patterns, and MSI readiness goals.
- **[lymvista/deskdive](https://github.com/lymvista/deskdive):** Lightweight native Rust HUD, click-through overlay, and capture-exclusion patterns.

## Planned Dependency Licensing Note

- **PyMuPDF** (planned for the optional PDF Study & Notes Companion) is distributed under **AGPL-3.0** unless commercially licensed. Review license compatibility (or keep it an optional user-installed module) before bundling it in any public MIT-licensed installer.
