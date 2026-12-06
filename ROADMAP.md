# QUASAR Terminal Roadmap

This roadmap outlines completed foundations and upcoming priorities for **QUASAR Terminal**. Priorities are shaped by real-world system administration workflows and community feedback in [GitHub Discussions](https://github.com/qzartec/quasar/discussions) and [Issues](https://github.com/qzartec/quasar/issues).

---

## Shipped Highlights (v6.29.x)

- **Unified Remote Workspace:** SSH/SFTP/SCP, RDP (IronRDP), VNC (RFB), FTP/FTPS, SMB, NFS, S3, local shells, and Serial/COM in a single native Rust binary.
- **Native Performance & Efficiency:** Event-driven UI wakeup (`WakeSender`) with near-zero idle CPU/GPU load and fast startup without Electron.
- **Linux Wayland Support:** Native Wayland clipboard and bidirectional Drag & Drop (`wl_data_device`), plus Fedora x86_64 RPM packaging.
- **In-App Updates with Release Notes:** Non-intrusive bottom-right update indicator opening a release-notes modal with **Skip**, **Remind later**, and **Update now**.
- **Security & Open-Source Governance:** Apache-2.0 + `NOTICE`, offline encrypted vault backed by OS secret storage (DPAPI / Secret Service), opt-in SSH AI Assistant (off by default), and CycloneDX SBOM in release packages.

---

## Next Up — Package Managers & Distribution

Making QUASAR Terminal a one-command install everywhere:

- [x] **Windows `Scoop`** official bucket (`qzartec/scoop-bucket`)
- [x] **Fedora `COPR`** official repository ([`qzartec/quasar-terminal`](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/)) — live builds for Fedora 43–45 with automatic `dnf` updates
- [x] **Linux universal `AppImage`** (`x86_64`, built on Ubuntu 22.04 for broad glibc compatibility across Ubuntu, Debian, Mint, Arch, and Fedora)
- [ ] **Windows `winget`** — PR validated & CLA signed ([microsoft/winget-pkgs#498404](https://github.com/microsoft/winget-pkgs/pull/498404)), awaiting final moderator merge
- [ ] **Windows `Chocolatey`** ([`quasar-terminal`](https://community.chocolatey.org/packages/quasar-terminal)) — automated Validator & Verifier checks passed, awaiting final moderator approval
- [ ] **Linux `Flathub` (Flatpak)** — offline manifest & AppStream metainfo prepared (`qzartec/flathub`), pending PR submission
- [ ] **Arch Linux `AUR`** (`quasar-terminal-bin`) — package prepared, pending upload

---

## Planned Product & Protocol Enhancements

- [ ] **macOS (Apple Silicon & Intel)** native build & packaging evaluation
- [ ] **Signed Releases:** Authenticode signing for Windows releases and GPG signing for Linux RPM/AppImage packages
- [ ] **SSH & Terminal:** Multiplexed session templates, richer snippet variables, and enhanced terminal theme sharing
- [ ] **RDP & VNC:** Expanded remote audio/video diagnostics and multi-monitor layout presets
- [ ] **File Manager:** Additional cloud storage adapters and batch transfer scheduling
- [ ] **AI Assistant:** Expanded local model workflow presets while preserving strict opt-in consent and secret redaction

---

## How to Influence the Roadmap

- Share feature ideas or vote on existing proposals in [GitHub Discussions](https://github.com/qzartec/quasar/discussions).
- Report bugs using our [Issue Templates](https://github.com/qzartec/quasar/issues/new/choose).
- Want to contribute? Check [CONTRIBUTING.md](CONTRIBUTING.md) and look for `good first issue` labels.
