# Native Windows client

See the [Windows client guide](windows/README.md) for setup, testing, and MSI packaging, and the [repository map](MONOREPO.md) for the shared crates.

Run a headless workspace check from the repository root:

```powershell
cargo check --locked --workspace --manifest-path clients/Cargo.toml
```
