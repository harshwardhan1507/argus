# Security

## Reporting a vulnerability

Please report privately to the maintainers (open a private security advisory on the repository once it is public). Do not open a public issue for vulnerabilities. We aim to reply within 7 days.

## Official downloads

Use the [A.R.G.U.S. releases page](https://github.com/harshwardhan1507/argus/releases) and compare the Windows MSI with `SHA256SUMS` from the same release. Releases carry an SBOM and build provenance. The MSI itself is currently unsigned. Report look-alike download sites through the repository issue tracker.

## Windows capture and input

Review the [Windows client guide](clients/windows/README.md) for mode, consent, and stop controls. When you configure a hosted model, the model can receive captures and instructions from the session. The Windows client hides supported desktop password manager windows by default. Browser extension popups, web vaults, and custom controls may not be covered.

Keep local logs private. Requests may contain personal data, and a request can persist in task history. Keep provider credentials out of requests, logs and source control.
