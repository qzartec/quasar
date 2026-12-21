<div align="center">

<img src="assets/codebase-256.png" alt="QUASAR Terminal — Native Rust SSH, SFTP, RDP, and VNC Client" width="112" height="112" />

# QUASAR Terminal

**Free, open-source native Rust SSH/SFTP, RDP, and VNC client with a dual-pane file manager, code editor, and network diagnostics for Windows and Linux.**

Built for speed and transparency — no browser runtime, no account, no subscription, and no telemetry.

[![License](https://img.shields.io/badge/License-Apache--2.0-2ea043?style=flat-square)](LICENSE)
[![CI](https://github.com/qzartec/quasar/actions/workflows/ci.yml/badge.svg)](https://github.com/qzartec/quasar/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/qzartec/quasar?style=flat-square&color=f0883e)](https://github.com/qzartec/quasar/releases)
[![Downloads](https://img.shields.io/github/downloads/qzartec/quasar/total?style=flat-square&color=8957e5)](https://github.com/qzartec/quasar/releases)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20x64%20%7C%20Linux%20x86__64-1f6feb?style=flat-square)](https://github.com/qzartec/quasar/releases)
[![Discussions](https://img.shields.io/badge/GitHub-Discussions-39c5cf?style=flat-square)](https://github.com/qzartec/quasar/discussions)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-dea584?style=flat-square)](Cargo.toml)

**English** | [Deutsch](docs/i18n/README.de.md) | [Español](docs/i18n/README.es.md) | [Français](docs/i18n/README.fr.md) | [简体中文](docs/i18n/README.zh-CN.md) | [Русский](docs/i18n/README.ru.md)

[Screenshots](#screenshots) · [Capabilities](#supported-protocols--capabilities) · [Why Native Rust?](#why-native-rust) · [Installation](#installation) · [Security](#security--supply-chain-transparency) · [Roadmap](ROADMAP.md) · [FAQ](#frequently-asked-questions)

<br />

<img src="docs/images/quasar-demo.gif" alt="QUASAR Terminal live walkthrough — SSH/SFTP Explorer, Dual-Pane File Manager, Code Editor, AI Assistant, and Network Tools" width="900" />

</div>

---

## Overview

**QUASAR Terminal** is a lightweight, cross-platform remote-access workspace written in native Rust (`egui`) for system administrators, DevOps engineers, and developers on **Windows** and **Linux** (including native **Wayland** and X11).

It combines a fast SSH terminal emulator, integrated SFTP file browser, RDP and VNC remote desktop clients, a cross-protocol dual-pane file manager (SSH/SFTP, SCP, FTP/FTPS, SMB, NFS, S3), a syntax-highlighted code editor, local servers, and IPv6-ready network utilities in a single native executable.

- **Native Rust performance:** instant startup, event-driven UI rendering, and near-zero CPU/GPU load while idle.
- **Free for personal and commercial use:** licensed under **Apache-2.0** with unlimited saved sessions, no cloud lock-in, and no usage tracking.
- **Security-first design:** offline encrypted credential vault backed by OS-native key storage (Windows DPAPI / Credential Manager and Linux Secret Service), plus an optional AI terminal assistant that is completely disabled by default.

---

## Screenshots

<p align="center">
  <img src="docs/images/01-workspace-map.png" alt="QUASAR Terminal workspace and interactive server map" width="860" /><br />
  <sub><b>Workspace &amp; Server Map</b> — saved connections grouped by environment with interactive server topology.</sub>
</p>

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/images/02-ssh-explorer-ai.png" alt="SSH Terminal, SFTP Explorer, and Opt-in AI Assistant" /><br />
      <sub><b>SSH Terminal + SFTP Explorer + Opt-in AI</b></sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/images/03-file-manager.png" alt="Dual-Pane Cross-Protocol File Manager" /><br />
      <sub><b>Dual-Pane Cross-Protocol File Manager</b></sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/images/04-code-editor.png" alt="Code Editor with Syntax Highlighting and Floating Find/Replace" /><br />
      <sub><b>Code Editor &amp; Floating Find/Replace</b></sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/images/05-network-ping.png" alt="Multi-Host Ping Monitor with RTT Charts" /><br />
      <sub><b>Multi-Host Ping Monitor &amp; RTT Charts</b></sub>
    </td>
  </tr>
</table>

---

## Supported Protocols & Capabilities

| Category | Supported Protocols & Features |
|---|---|
| **Terminal & Shell** | SSH (`libssh2` + full OpenSSH SFTP `ssh -s sftp` & KEX diagnostics) with **low-latency batched rendering & interactive SSH priority**, **interactive schematic split layouts** (6 layouts on tab long-press or context menu, drag-and-drop into sectors, active-split highlight, Reset Split button, and pinned-tab persistence), **light-green active tab highlight & SSH top-right frame identity (group, name, IP with streamer-mode masking)**, **hardened SSH `Ctrl+C` & arrow-key input reliability**, **native PIV smart card SSH authentication over PC/SC** (RSA-2048/3072/4096, ECDSA P-256/P-384, Ed25519, slot selection, Vault-isolated PIN, and post-`PK_OK` touch confirmation), **`Prefer SSH agent first` profile option & automatic system SSH agent fallback**, **adaptive VPN-bypass routing**, **`Shift`/`Alt` quick submenus (1-second hold or fast double-tap)** (Passwords & Command History with `1`–`9` shortcuts), **keyboard-layout indicator on the cursor and password/Vault fields** (green for English, orange for other layouts), **real authenticated SSH/RDP connection tests & SSH Vault save prompt**, **quick per-group `+` connection creation**, **global toggleable SSH monitoring**, **Smart Paste Guard**, **`PROD`/`STG`/`LAB` environment barriers**, **Output Highlighting** with regex rules editor, **`OSC 8` hyperlinks & `OSC 133` shell integration**, **built-in `ZMODEM` (`sz`/`rz`)**, **`ssh-copy-id`**, **staged `Run on N Hosts`**, **auto-logging & HTML/TXT export**, **Tear-off session windows**, **Command Palette (`Ctrl+K`) + Quick Connect**, Local Shell (PowerShell, cmd, WSL, bash/zsh), Serial / COM presets & Overlapped I/O, Jump Hosts, SOCKS5 & HTTP proxies |
| **Remote Desktop** | RDP (IronRDP on Windows & Linux: **live selectable connection log terminal**, **TLS 1.2 compatibility fallback**, **real connection test & reachability ping markers**, multi-monitor, clipboard control, drive & USB redirection, Entra ID / AAD, Touch & Relative Mouse, audio, smart-card logon, RD Gateway, failure diagnostics & confirmed NLA retry, `.rdp` import/export), VNC (RFB with clipboard sync & fullscreen) |
| **File Transfer & Explorer** | Integrated SSH Explorer (directory tree, follow-terminal sync, resumable transfers, **interactive SFTP conflict cards**, **Open terminal here**, inline error banners), Dual-Pane File Manager across Local Disk, SFTP, SCP, FTP/FTPS, **SMB/network shares**, NFS, and **virtualized S3 / S3-compatible object storage browser** with server-to-server copy and bidirectional native Drag & Drop (Windows, GNOME/Wayland, X11) |
| **Code & Text Editor** | Syntax highlighting (`syntect` / `two-face`), floating Find & Replace (regex, case, whole word), JSON/XML formatting, undo/redo, multi-stage `sudo` / `doas` remote file save & `0600 root` reading |
| **Network Diagnostics** | Unified native **3D Network Topology** on Windows & Linux (multi-layer discovery, VPN/proxy catch-all guard, severity-colored nodes with Name + IP labels, XLSX export), Traceroute with 5pt red route map (WebView2 on Windows, native OSM view on Linux), multi-host Ping monitor with RTT charts & CSV export, TCP port scanner, Wake-on-LAN, searchable sortable Error Logs with zoomable copy-on-select details, full IPv6 support |
| **Local Servers & Automation** | Built-in SFTP/SSH, HTTP, TFTP, VNC, and NFS servers; terminal macro recording and replay; SSH port-forwarding tunnels |
| **Optional AI Assistant & Agent Control** | Disabled by default (unified under **Settings → AI**); built-in SSH AI Assistant with per-session consent, local loopback Chat Completions HTTP inference servers & HTTPS APIs, secret masking, manual command & **`ui_action`** confirmation (including direct remote file open in editor), **full 64 KiB replies**, safe failed-question retry, parallel-tab history persistence, and editable **Task goal** continuity; plus **opt-in four-level External AI Agent Control** (`quasar-terminal mcp` with 23 tools & 4 resources, `quasar-terminal ctl` with 14 subcommands, AccessKit/UIA & AT-SPI2, Set-of-Mark redacted screenshots, in-app **AI Agent Guide**, and bundled `AI-AGENT-GUIDE.md` & `llms.txt`) |
| **Platforms & Updates** | Windows x64 (**standalone native GUI installer `setup.exe` with animated quasar sidebar**, Portable ZIP, Direct3D 12 / WARP Software / Glow, AccessKit/UIA, native window tiling), Linux x86_64 (native Wayland clipboard, Drag & Drop & AT-SPI2, X11, system tray, Fedora RPM, `.deb`, AppImage, Homebrew & Nix Flake), **Minimalist zero-repaint mode**, **Confirmations & Remembered Decisions center**, **Named Vault Credentials & `known_hosts` manager**, **read-only Enterprise Policy mode**, external session importers & full `ssh_config`, locale-independent in-app updates with **web-style What's New modal** & `UPDATE` logging, 75%–175% DPI scaling, 6 UI languages |

---

## Key Highlights

### Unified SSH Terminal & SFTP Explorer
A single SSH connection powers both the high-throughput interactive terminal and the side **SSH Explorer** panel. Arrange multi-pane workspaces with **interactive schematic split layouts** (6 layouts on tab long-press or context menu, drag-and-drop into sectors, light-green active tab highlight, bright green active-split outline, and pinned-tab persistence), identify every remote session at a glance via the **SSH top-right frame badge (group, name, and IP with streamer-mode masking)**, rely on hardened **`Ctrl+C` & arrow-key handling** across resizes and `sh`/`bash` hosts, authenticate via **native PIV smart cards over PC/SC** (with slot selection, Vault-isolated PIN, and post-`PK_OK` touch confirmation) or prioritize the **system SSH agent** per profile, hold **`Shift`** (1 second) or fast double-tap **`Shift`** for the **Passwords** quick submenu (`Shift+1`–`9`) — or **`Alt`** for **Command History** (`Alt+1`–`9`) — right at the cursor, see your active keyboard layout at a glance via the **green (English) / orange (other layout) terminal cursor and password/Vault field borders**, create connections directly inside any group via the inline **`+`** header button, toggle server monitoring globally from the compact status bar, protect production sessions with **Smart Paste Guard** and **`PROD`/`STG`/`LAB` barriers**, highlight output with regex rules, jump across `OSC 133` commands, click `OSC 8` links, transfer files with built-in **`ZMODEM`** or full **OpenSSH SFTP**, run staged **`Run on N Hosts`** rollouts, detach tabs into **tear-off windows**, and search everything via **`Ctrl+K` Command Palette**.

### Dual-Pane Cross-Protocol File Manager
Manage files across **Local Disk, SSH/SFTP, FTP/FTPS, SMB, NFS, and S3 / S3-compatible object storage** in two independent panels. Run direct server-to-server transfers with two-layer progress tracking (active file + batch total), recursive search, and native Drag & Drop on Windows, Linux GNOME/Wayland (`wl_data_device`), and X11 (`XDND v5`).

### Built-in Code Editor, Network Topology & Error Logs
Edit remote configuration files and scripts directly with syntax highlighting, regex Find & Replace, JSON/XML formatting, and a multi-stage `sudo` / `doas` remote save pipeline (supporting atomic SFTP, bind-mount/ACL in-place fallback, session password reuse, and privileged `0600 root` reading). Map local networks in a unified native **3D Network Topology** across Windows and Linux with severity-colored open-port nodes (orange/red) labeled by hostname and IP, trace routes on a live OpenStreetMap canvas with bold red 5pt paths, monitor multi-host Ping RTT charts, and inspect connection issues in a sortable, searchable **Error Log** table with zoomable, select-to-copy details.

### Privacy-Preserving Optional AI Assistant
The built-in AI assistant makes **zero network requests** unless explicitly enabled and approved for a specific SSH session. Connect it to a local loopback Chat Completions HTTP inference server or an external HTTPS API provider. Sensitive output is masked programmatically before transmission, and every proposed command requires explicit user review and confirmation.

### AI Agent Control & Automation Documentation
QUASAR Terminal exposes opt-in, fail-closed four-level AI agent control (stdio MCP server, `ctl` CLI, native AccessKit/UIA & AT-SPI2 accessibility trees, Set-of-Mark redacted screenshots, and confirmed built-in `ui_action` proposals) organized under **Settings → AI** alongside a self-contained in-app **AI Agent Guide**:
- [llms.txt](llms.txt) — concise machine-readable index for AI agents.
- [AI-AGENT-GUIDE.md](AI-AGENT-GUIDE.md) — quickstart operational playbook, MCP config snippet, fastest call order, and error-code recovery.
- [docs/AI-AGENT-CONTROL.md](docs/AI-AGENT-CONTROL.md) — full technical reference covering all 23 MCP tools, 4 MCP resources, 14 `ctl` subcommands, `automation_id` taxonomy, built-in `ui_action` allowlist, and Enterprise Policy controls.

---

## Why Native Rust?

| Dimension | QUASAR Terminal | Browser-based Clients | Proprietary Commercial Suites |
|---|---|---|---|
| **Runtime & Startup** | Single native Rust (`egui`) binary, instant start | Bundled browser + JavaScript runtime | Native or managed runtimes, heavier installers |
| **Idle CPU / GPU Load** | Event-driven wakeup (`~0%` idle CPU/GPU) | Persistent browser/renderer processes | Varies by engine |
| **Protocols Included** | SSH/SFTP/SCP, RDP, VNC, FTP/FTPS, SMB, NFS, S3, Serial | Usually SSH/SFTP only (RDP/VNC via plugins or missing) | Full suite often gated behind paid tiers |
| **Linux & Wayland** | First-class Linux support + native Wayland DnD & clipboard | XWayland or webview wrapper | Often Windows-only or limited Linux support |
| **Commercial / Team Use** | **100% free** — unlimited sessions, no per-seat fees | Free core, paid sync/team add-ons | Per-seat license or recurring subscription |
| **Privacy & Accounts** | Offline-first, zero telemetry, no account required | Often prompts for cloud account / sync | License activation or cloud sync |
| **License & Auditability** | **Apache-2.0** + CycloneDX SBOM included | Open source (varies) | Closed source |

---

## Installation

### Pre-built Releases & Package Managers
Download the latest verified release from [GitHub Releases](https://github.com/qzartec/quasar/releases) — locale-independent built-in updates (plus manual **Settings → Check for updates**) notify you when a new version is available and open a **web-style What's New modal** with categorized feature cards, vector icons, and aggregated release notes (**Update now**, **Remind later**, **Skip**):

- **Windows x64 (Scoop):**
  ```powershell
  scoop bucket add qzartec https://github.com/qzartec/scoop-bucket
  scoop install qzartec/quasar-terminal
  ```
- **Windows x64 (`winget` — automated checks & CLA passed in [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs/pulls?q=is%3Apr+Qzartec.QuasarTerminal), awaiting final merge):**
  ```powershell
  winget install Qzartec.QuasarTerminal
  ```
- **Windows x64 (`Chocolatey` — automated checks passed on [community.chocolatey.org](https://community.chocolatey.org/packages/quasar-terminal), awaiting moderator approval):**
  ```powershell
  choco install quasar-terminal
  ```
- **Windows x64 (Native Installer — recommended):** Download and run `QUASAR-<version>-win64-setup.exe` from [GitHub Releases](https://github.com/qzartec/quasar/releases) for guided installation with Start Menu/Desktop shortcuts, Windows Installed apps registration (`uninstall.exe` preserves your profile and Vault), SHA-256 verification, and seamless in-app auto-updates (supports `--silent`).
- **Windows x64 (Portable ZIP):** Download `QUASAR-<version>-win64.zip` from [GitHub Releases](https://github.com/qzartec/quasar/releases), extract, and launch `QUASAR.exe` (pass `--portable` for portable profile storage).
- **Fedora Linux x86_64 ([COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — recommended, Fedora 43–45 with automatic `dnf` updates):**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64 (Direct RPM — one-line install/upgrade):**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal-6.42.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64 (`.deb` package):**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal_6.42.0_amd64.deb
  sudo apt install ./quasar-terminal_6.42.0_amd64.deb
  ```
- **Linux x86_64 (Universal AppImage — Ubuntu, Debian, Mint, Arch, Fedora):**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/QUASAR-Terminal-6.42.0-x86_64.AppImage
  chmod +x QUASAR-Terminal-6.42.0-x86_64.AppImage
  ./QUASAR-Terminal-6.42.0-x86_64.AppImage
  ```
- **Linux x86_64 (Homebrew):**
  ```bash
  brew tap qzartec/tap && brew install quasar-terminal
  ```
- **Nix / NixOS (Flake):**
  ```bash
  nix run github:qzartec/quasar
  ```
- **Linux (Flatpak / Flathub — manifest prepared, pending review):** `io.github.qzartec.QuasarTerminal` ([qzartec/flathub](https://github.com/qzartec/flathub/tree/io.github.qzartec.QuasarTerminal)).

> **More Package Managers:** Arch Linux `AUR` (`quasar-terminal-bin`) is prepared and tracked in [ROADMAP.md](ROADMAP.md).

### Build from Source

#### Prerequisites
- **Rust** toolchain matching `rust-version` in [Cargo.toml](Cargo.toml) (or newer)
- **Linux (Fedora / Ubuntu / Debian):** `gcc`, `g++`, `cmake`, `pkg-config`, OpenSSL development headers, `gtk3`, `webkit2gtk4.1`, `libxcb`, `wayland`, `libxkbcommon`, `alsa`, and `dbus`

```bash
git clone https://github.com/qzartec/quasar.git
cd quasar
cargo build --release --locked
```

On Linux, install the compiled binary and `.desktop` launcher locally with:
```bash
./packaging/linux/install.sh
```

---

## Security & Supply-Chain Transparency

- **Open-source & auditable:** full Rust source code published under **Apache-2.0**.
- **Zero telemetry:** no analytics, crash uploads, or mandatory cloud accounts — all profiles and credentials remain local.
- **OS-backed secret storage:** encrypted local vault integrated with Windows DPAPI / Credential Manager and Linux Secret Service (`keyring`).
- **Complete compliance artifacts:** release packages ship with `THIRD-PARTY-NOTICES.txt`, a CycloneDX SBOM (`sbom.cdx.json`), and required MPL-2.0 dependency source archives. No required GPL/AGPL/LGPL dependencies; source-built OpenH264 is excluded.
- **Vulnerability reporting:** see [SECURITY.md](SECURITY.md).

---

## Frequently Asked Questions

**Is QUASAR Terminal free for commercial and enterprise use?**  
Yes. QUASAR Terminal is free and open source under the Apache License 2.0, with no session limits, paid tiers, or per-seat fees for individuals or organizations.

**Does QUASAR Terminal send telemetry or require an account?**  
No. It runs entirely locally without registration or background telemetry. External requests are made only when you initiate a connection or explicitly opt into an online feature (such as map tiles or an AI provider).

**Which platforms and display servers are supported?**  
QUASAR Terminal runs natively on Windows x64 (Direct3D/WGPU) and Linux x86_64, including native Wayland clipboard and Drag & Drop support alongside X11.

**Can I use a local LLM with the SSH AI assistant?**  
Yes. The AI assistant is disabled by default; once enabled for a session, it works with local loopback Chat Completions HTTP inference servers as well as HTTPS API providers.

---

## Contributing & Community

Bug reports, feature ideas, and pull requests are welcome!
- Join [GitHub Discussions](https://github.com/qzartec/quasar/discussions) for questions, tips, and feature requests.
- See [ROADMAP.md](ROADMAP.md) for planned milestones and package-manager rollouts.
- Please review [CONTRIBUTING.md](CONTRIBUTING.md) and our [Code of Conduct](CODE_OF_CONDUCT.md) before submitting changes.

---

## License & Attribution

QUASAR Terminal is licensed under the **Apache License, Version 2.0** — see [LICENSE](LICENSE) and [NOTICE](NOTICE).

Per Section 4(d) of the Apache License 2.0, any derivative work or fork that you distribute must retain a readable copy of the attribution notices in [NOTICE](NOTICE).

Copyright © 2026 Andrey Filatov, Egor Filatov.
