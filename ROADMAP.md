# QUASAR Terminal Roadmap

This roadmap outlines completed foundations and upcoming priorities for **QUASAR Terminal**. Priorities are shaped by real-world system administration workflows and community feedback in [GitHub Discussions](https://github.com/qzartec/quasar/discussions) and [Issues](https://github.com/qzartec/quasar/issues).

---

## Shipped Highlights (v6.42.0)

- **Four-Level Opt-in AI Agent Control & Automation:** Fail-closed local agent automation unified under **Settings → AI** — stdio MCP server (`quasar-terminal mcp`, 23 tools & 4 resources), `quasar-terminal ctl` CLI (14 subcommands) over owner-only authenticated IPC, native AccessKit/UIA & Linux AT-SPI2 accessibility trees with locale-independent `automation_id` controls, Set-of-Mark redacted screenshots, built-in SSH AI Assistant `ui_action` proposals (including direct remote file open in editor), in-app **AI Agent Guide**, and bundled `AI-AGENT-GUIDE.md` & `llms.txt`.
- **Unified Remote Workspace, Schematic Splits & PIV Smart Cards:** SSH/SFTP/SCP, RDP (IronRDP with live selectable connection log terminal, TLS 1.2 fallback, USB redirection, Entra ID, Touch, Relative Mouse, multi-monitor on Windows & Linux), VNC (RFB), FTP/FTPS, SMB, NFS, S3, local shells, and Serial/COM in a single native Rust binary; interactive schematic split layouts (6 layouts, sector drag-and-drop, light-green active tab highlight, SSH top-right frame identity badge, pinned-tab persistence) and native PIV smart card SSH over PC/SC with touch confirmation.
- **Resilient SSH Input, Networking & Quick Submenus:** Hardened SSH `Ctrl+C` & arrow-key reliability (`bash` bootstrap upgrade, `DECCKM` reset, console control guard, multibyte UTF-8 Ctrl-hover safety), adaptive multi-method SSH connection routing with VPN bypass, 1-second hold / fast double-tap `Shift`/`Alt` quick submenus (**Passwords** & **Command History** with `1`–`9` shortcuts), keyboard-layout indicators, Smart Paste Guard, `PROD`/`STG`/`LAB` barriers, `OSC 8`/`OSC 133`, `ZMODEM`, staged `Run on N Hosts`, `Ctrl+K` Command Palette, and multi-stage `sudo`/`doas` remote file saving.
- **Native Performance, Installer & Linux Wayland Support:** Event-driven UI wakeup with near-zero idle CPU/GPU load, standalone native Windows `setup.exe` installer with animated quasar sidebar, web-style What's New update modal, native Wayland/GNOME & X11 Drag & Drop and clipboard, unified native **3D Network Topology**, OpenStreetMap Traceroute, Fedora RPM, `.deb`, universal AppImage, Homebrew Tap, and Nix Flake packaging.
- **Security & Open-Source Governance:** Apache-2.0 + `NOTICE`, offline encrypted vault backed by OS secret storage (Windows DPAPI / Linux Secret Service + named Vault credentials & `known_hosts` manager), read-only Enterprise Policy mode, strict Vault/Auth/confirmation isolation for agent control, and CycloneDX SBOM in release packages.

---

## Next Up — Package Managers & Distribution

Making QUASAR Terminal a one-command install everywhere:

- [x] **Windows native installer (`setup.exe`) & Portable ZIP** on [GitHub Releases](https://github.com/qzartec/quasar/releases)
- [x] **Windows `Scoop`** official bucket (`qzartec/scoop-bucket`)
- [x] **Fedora `COPR`** official repository ([`qzartec/quasar-terminal`](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/)) — live builds for Fedora 43–45 with automatic `dnf` updates
- [x] **Debian / Ubuntu `.deb`** package attached to Linux releases
- [x] **Linux universal `AppImage`** (`x86_64`, built on Ubuntu 22.04 for broad glibc compatibility across Ubuntu, Debian, Mint, Arch, and Fedora)
- [x] **Linux `Homebrew`** tap (`qzartec/tap`)
- [x] **`Nix` / `NixOS`** (`flake.nix`)
- [ ] **Windows `winget`** — automated checks & CLA passed ([microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs/pulls?q=is%3Apr+Qzartec.QuasarTerminal)), awaiting final moderator merge
- [ ] **Windows `Chocolatey`** ([`quasar-terminal`](https://community.chocolatey.org/packages/quasar-terminal)) — automated Validator & Verifier checks passed, awaiting final moderator approval
- [ ] **Linux `Flathub` (Flatpak)** — offline manifest & AppStream metainfo prepared (`qzartec/flathub`), pending review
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
