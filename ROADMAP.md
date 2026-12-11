# QUASAR Terminal Roadmap

This roadmap outlines completed foundations and upcoming priorities for **QUASAR Terminal**. Priorities are shaped by real-world system administration workflows and community feedback in [GitHub Discussions](https://github.com/qzartec/quasar/discussions) and [Issues](https://github.com/qzartec/quasar/issues).

---

## Shipped Highlights (v6.35.x)

- **Unified Remote Workspace & Full Windows/Linux Parity:** SSH/SFTP/SCP, RDP (IronRDP with USB redirection, Entra ID, Touch, Relative Mouse, multi-monitor on both Windows & Linux), VNC (RFB), FTP/FTPS, SMB, NFS, S3, WinRM, local shells, and Serial/COM in a single native Rust binary.
- **Resilient SSH Networking & Quick Submenus:** Automatic 20-second SSH keepalive heartbeats, adaptive multi-method SSH connection routing (direct, physical-NIC VPN bypass, OS proxy, IPv4-only, compatibility handshake, OpenSSH fallback) with per-server route memory, 0.5s `Shift`/`Alt` hold quick submenus (**Passwords** & **Command History** with `1`–`9` shortcuts), and a multi-stage `sudo`/`doas` remote file save & `0600 root` reading pipeline.
- **Native Performance & Linux Wayland Support:** Event-driven UI wakeup (`WakeSender`) with near-zero idle CPU/GPU load, native Wayland/GNOME & X11 Drag & Drop and clipboard, Linux system tray, unified native **3D Network Topology** across Windows & Linux, OpenStreetMap Traceroute, Fedora RPM & universal AppImage packaging.
- **Diagnostics & Workspace Polish:** Manual **Check for updates** in Settings & command palette, reliable maximized window state persistence, Appearance setup wizard, redesigned sortable Connection Error Log table with zoomable select-to-copy details, VPN catch-all guards & severity-colored nodes (orange/red) with Name + IP labels in Network Topology, 5pt red traceroute map lines, and Saved Connections collapse persistence with pinned tabs.
- **Security & Open-Source Governance:** Apache-2.0 + `NOTICE`, offline encrypted vault backed by OS secret storage (DPAPI / Secret Service + TPM/PIV hardware factors), opt-in SSH AI Assistant (off by default), and CycloneDX SBOM in release packages.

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
