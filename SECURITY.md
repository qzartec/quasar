# Security Policy

## Supported Versions

Security fixes are provided for the latest released version of QUASAR Terminal.

## Reporting a Vulnerability

Please **do not** open a public GitHub Issue for security vulnerabilities.

Instead, report vulnerabilities privately via GitHub Security Advisories:
- Go to the repository's **Security** tab → **Advisories** → **Report a vulnerability**.

Please include:
- A clear description of the vulnerability and its impact.
- Steps to reproduce (or a minimal proof-of-concept).
- Affected version and platform (Windows / Linux).

We will acknowledge receipt as soon as possible and coordinate a fix before public disclosure.

## Security Architecture Highlights

- **No telemetry, no cloud account required:** QUASAR Terminal operates locally and connects only to endpoints explicitly configured by the user.
- **Credential storage:** Saved secrets are stored in an encrypted vault backed by OS-native protection (Windows DPAPI / Credential Manager, Linux Secret Service).
- **Optional AI Assistant:** Disabled by default. Requires explicit per-session user consent, masks detected secrets prior to transmission, never runs commands automatically without confirmation (except an explicit narrow diagnostic allowlist when auto-mode is enabled), and sends commands only to the consented terminal session.
- **Opt-in External AI Agent Control:** Disabled by default (fail-closed) and starts in read-only mode. Uses owner-only local IPC (Windows Named Pipe with SDDL DACL and `PIPE_REJECT_REMOTE_CLIENTS`; Linux Unix domain socket with `SO_PEERCRED`), constant-time token verification with dual-clock replay protection, strict exclusion of Password Vault and authentication windows from UI trees and screenshots, protected confirmation modals, and Enterprise Policy enforcement.
- **Third-party transparency:** Releases ship with `THIRD-PARTY-NOTICES.txt`, a CycloneDX SBOM (`sbom.cdx.json`), and required MPL-2.0 dependency source archives.
