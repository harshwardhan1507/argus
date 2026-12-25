# Repository layout

- `clients/windows/` contains the native Windows client and MSI packaging.
- `clients/core/` contains shared client behavior and protocol integration.
- `clients/protocol/` contains the Rust protocol types.
- `clients/brain/` contains the Rust gate, line parser and Python compatibility crates.
- `src/freefall/` contains the Python brain.
- `protocol/` contains the wire specification.
- `docs/` contains project documentation.

The Rust workspace manifest is `clients/Cargo.toml`.
