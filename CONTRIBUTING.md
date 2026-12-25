# Contributing to A.R.G.U.S.

Use Windows, a current Rust MSVC toolchain, and Python 3.13. The workflows pin the versions used in CI. Run the following from the repository root:

```powershell
py -3.13 -m venv .venv
.venv/Scripts/python.exe -m pip install -e ".[dev]"
$env:FREEFALL_PYTHON = (Resolve-Path .venv/Scripts/python.exe).Path
Remove-Item Env:FREEFALL_WINDOWS_E2E -ErrorAction SilentlyContinue
cargo check --locked --workspace --manifest-path clients/Cargo.toml
cargo test --locked --workspace --manifest-path clients/Cargo.toml
.venv/Scripts/python.exe -m pytest
```

The Windows desktop integration tests require an isolated runner and explicit opt-in. The [Windows client guide](clients/windows/README.md) documents the fixture and packaging checks. CI also validates formatting, dependencies, the protocol, and workflow policy. See the [documentation index](docs/README.md) and [security policy](SECURITY.md).
