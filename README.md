# A.R.G.U.S. — Autonomous Reasoning and General Utility System

**A.R.G.U.S.** is a standalone, low-latency, native Windows/Rust voice and screen AI assistant (Personal OS Companion) designed for $0-friendly workflows on standard laptops (Intel Core i5 / Arc iGPU / 16 GB RAM).

> Originally built on the Windows/Rust foundation of [walidboulanouar/freefall](https://github.com/walidboulanouar/freefall) (MIT License).  
> This repository (`harshwardhan1507/argus`) is an **independent standalone project** and is **not** an official release of `walidboulanouar/freefall`. See [`NOTICE.md`](NOTICE.md) for full attribution.

- **Windows Blueprint & Phase Roadmap:** [`docs/windows-roadmap.md`](docs/windows-roadmap.md)
- **A.R.G.U.S. Obsidian Vault (open directly in Obsidian):** [`docs/argus-vault/00 - Home (MOC).md`](docs/argus-vault/00%20-%20Home%20(MOC).md)
- **Windows Integration Notes:** [`docs/windows-desktop-integration.md`](docs/windows-desktop-integration.md)
- **Voice Diagnostics & Measurements:** [`docs/windows-voice-diagnostics.md`](docs/windows-voice-diagnostics.md)
- **Windows Client & Packaging:** [`clients/windows/README.md`](clients/windows/README.md)

## Install

Get the Windows MSI and its `SHA256SUMS` from the same [A.R.G.U.S. release](https://github.com/harshwardhan1507/argus/releases). Compare the published hash with the hash of the downloaded MSI before installing:

```powershell
Get-FileHash Freefall-windows-x64.msi -Algorithm SHA256
Select-String -Path SHA256SUMS -Pattern Freefall-windows-x64.msi
```

The release workflow prepares an SBOM and build provenance for the release files. See [Security](SECURITY.md) for reporting and download guidance.

## Develop on Windows

See the [Windows client guide](clients/windows/README.md) for dependencies, build and packaging instructions. The [documentation index](docs/README.md) links to the architecture, implementation roadmap and diagnostics. For setup and headless checks, see [Contributing](CONTRIBUTING.md).

[MIT license](LICENSE) · [Third-party notices](NOTICE.md)
