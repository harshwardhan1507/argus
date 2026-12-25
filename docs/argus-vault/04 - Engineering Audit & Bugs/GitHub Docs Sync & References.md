---
title: GitHub Docs Sync & References
tags:
  - argus
  - github
  - upstream
  - sync
status: reference
updated: 2026-12-25
---

# GitHub Docs Sync & Upstream References

> [!warning] Transparency Note on GitHub Sync
> Because `harshwardhan1507/freefall` is not directly reachable via Git from the cloud chat environment, this vault merges all **verified upstream v0.3.1 documentation** and all **Phase 0 audit data** captured in our session. Run the PowerShell script below on your PC to copy the raw markdown/workflow files from `D:\Programming\Freefall-Windows` directly into this vault.

---

## Upstream Freefall v0.3.1 Highlights (Dec 23, 2026 — Must Preserve in Phase 1 Merge)
- **Windows Model Error Propagation:** Invalid model settings stop immediately and surface the brain's real error instead of generic `bad_event`.
- **Password Manager Blackout:** Windows screen captures black out 1Password, Bitwarden, KeePassXC, etc. on every frame.
- **Windows Password Field Detection:** Detects password fields on Windows (matching macOS), enforcing confirmation before typing; clicks into the field first in Background mode.
- **Shell / PowerShell Obfuscation Blocking:** Catches `cmd` carets (`d^el`), PowerShell backticks, inline quotes, `%COMSPEC% /c del`, `$env:ComSpec`, and short `-EncodedCommand` forms.
- **All-in-One MSI (`Freefall-windows-x64.msi`):** Bundles Windows client, brain, and PSF-signed Python; in-place upgrade over v0.2.0/v0.3.0; Start Menu entry + `PATH` (`freefall-windows`, `freefall-brain`).
- **Cross-Platform Privacy & Safety:** Consent-before-first-frame, no typed text in logs, non-bypassable confirmations (logins/payments/second-send/Return in chat/Alt+F4/Ctrl+W/Q/F4), loop guards (3 consecutive refusals), Hinglish safety triggers (`"bhej do"`, `"mita do"`, `"kharid lo"`, `"bhugtan karo"`), and `gemini-live-1` / `gemini-live-duplex-1` defaults.

---

## PowerShell Script: Import Raw Repo Docs Into This Vault

Run this from your local Windows PC after unzipping `ARGUS-Vault` (update `$VaultPath` to where you saved the vault):

```powershell
$RepoPath  = "D:\Programming\ARGUS"
$VaultPath = "$RepoPath\docs\argus-vault\04 - Engineering Audit & Bugs\Imported Repo Docs"

New-Item -ItemType Directory -Force -Path $VaultPath | Out-Null

$DocsToCopy = @(
    "README.md",
    "docs\windows-roadmap.md",
    "docs\windows-desktop-integration.md",
    "docs\windows-voice-diagnostics.md",
    "clients\windows\README.md",
    ".github\workflows\ci.yml",
    ".github\workflows\windows-desktop-build.yml"
)

foreach ($rel in $DocsToCopy) {
    $src = Join-Path $RepoPath $rel
    if (Test-Path $src) {
        $safeName = ($rel -replace "[\\/]", "__")
        if ($safeName -notmatch "\.md$") { $safeName = "$safeName.md" }
        $dst = Join-Path $VaultPath $safeName
        if ($rel -match "\.yml$") {
            $body = Get-Content $src -Raw
            "---`ntitle: $rel`ntags: [argus, github-sync, workflow]`n---`n`n``````yaml`n$body`n``````" | Set-Content -Encoding UTF8 $dst
        } else {
            Copy-Item $src $dst -Force
        }
        Write-Host "Imported: $rel -> $safeName"
    } else {
        Write-Host "Skipped (not found): $rel"
    }
}
```

---

## Reference Links
- **Active Repo (A.R.G.U.S.):** `https://github.com/harshwardhan1507/argus`
- **Backup Fork:** `https://github.com/harshwardhan1507/freefall` (Draft PR `#1310` untouched)
- **Upstream:** `https://github.com/walidboulanouar/freefall`
- **Draft PR:** `https://github.com/walidboulanouar/freefall/pull/1310`
- **Release v0.3.1:** `https://github.com/walidboulanouar/freefall/releases/tag/v0.3.1`
- **Failed CI Run:** `https://github.com/harshwardhan1507/freefall/actions/runs/50626173487`
- **Design Inspiration:** `https://github.com/zickrian/isle` (Isle Notch) · `https://github.com/saadkamal/opensky` (Opensky UX patterns) · `https://github.com/lymvista/deskdive` (Rust HUD/DPI patterns)
