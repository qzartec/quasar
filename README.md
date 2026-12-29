<div align="center">

<img src="assets/codebase-256.png" alt="QUASAR Terminal — Native Rust SSH, SFTP, RDP, and VNC Client" width="112" height="112" />

# QUASAR Terminal

**Free, open-source native Rust SSH/SFTP, RDP, and VNC client with interactive split layouts, a dual-pane file manager, built-in Troy Disk Auditor, code editor, 3D network diagnostics, and opt-in MCP AI agent control for Windows and Linux.**

Built for speed and transparency — no browser runtime, no account, no subscription, and no telemetry.

[![License](https://img.shields.io/badge/License-Apache--2.0-2ea043?style=flat-square)](LICENSE)
[![CI](https://github.com/qzartec/quasar/actions/workflows/ci.yml/badge.svg)](https://github.com/qzartec/quasar/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/qzartec/quasar?style=flat-square&color=f0883e)](https://github.com/qzartec/quasar/releases)
[![Downloads](https://img.shields.io/github/downloads/qzartec/quasar/total?style=flat-square&color=8957e5)](https://github.com/qzartec/quasar/releases)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20x64%20%7C%20Linux%20x86__64-1f6feb?style=flat-square)](https://github.com/qzartec/quasar/releases)
[![Discussions](https://img.shields.io/badge/GitHub-Discussions-39c5cf?style=flat-square)](https://github.com/qzartec/quasar/discussions)
[![Built with Rust](https://img.shields.io/badge/Built%20with-Rust-dea584?style=flat-square)](Cargo.toml)

**English** | [Deutsch](docs/i18n/README.de.md) | [Español](docs/i18n/README.es.md) | [Français](docs/i18n/README.fr.md) | [简体中文](docs/i18n/README.zh-CN.md) | [Русский](docs/i18n/README.ru.md)

[Screenshots](#screenshots) · [Capabilities](#supported-protocols--capabilities) · [Why Native Rust?](#why-native-rust) · [AI & MCP Control](#ai-agent-control--automation-documentation) · [Installation](#installation) · [Security](#security--supply-chain-transparency) · [Roadmap](ROADMAP.md) · [FAQ](#frequently-asked-questions)

<br />

<img src="docs/images/quasar-demo.gif" alt="QUASAR Terminal v6.42 live walkthrough — Workspace & Server Map, Interactive Split Layouts, SSH/SFTP Explorer, Dual-Pane File Manager, Code Editor, 3D Network Topology, Ping Monitor, and Opt-in AI Agent Control" width="900" />

</div>

---

## Overview

**QUASAR Terminal** is a lightweight, cross-platform remote-access workspace written in native Rust (`egui`) for system administrators, DevOps engineers, and developers on **Windows x64** and **Linux x86_64** (including native **Wayland** and **X11**).

It brings together a low-latency SSH terminal emulator, interactive schematic split layouts, integrated SFTP Explorer, RDP and VNC remote desktop clients, a cross-protocol dual-pane file manager (Local Disk, SSH/SFTP, SCP, FTP/FTPS, SMB, NFS, S3), the built-in **Troy Disk Auditor** sunburst storage analyzer and cross-protocol backup/cleanup engine, a syntax-highlighted code editor with Markdown/JSON/Diff modes, local servers, native 3D network topology, IPv6-ready diagnostics, an optional SSH AI assistant, and fail-closed four-level AI agent control (MCP, CLI, AccessKit, Set-of-Mark) in a single native executable.

- **Native Rust performance:** instant startup, event-driven UI wakeup, and near-zero CPU/GPU load while idle.
- **Free for personal and commercial use:** licensed under **Apache-2.0** with unlimited saved sessions, no cloud lock-in, and zero telemetry.
- **Security-first design:** offline encrypted credential vault backed by OS-native key storage (Windows DPAPI / Credential Manager and Linux Secret Service), native PIV smart card SSH over PC/SC, Enterprise Policy controls (Windows ADMX/GPO & Linux JSON), and optional AI/agent features completely disabled by default.

---

## Screenshots

<p align="center">
  <img src="docs/images/01-workspace-map.png" alt="QUASAR Terminal workspace and animated quasar server map" width="860" /><br />
  <sub><b>Workspace &amp; Server Map</b> — saved connections grouped by environment with per-group quick creation and an animated quasar topology.</sub>
</p>

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/images/06-split-layouts.png" alt="Interactive Multi-Pane Schematic Split Layouts and SSH Frame Identity Badges" /><br />
      <sub><b>Interactive Split Layouts &amp; SSH Frame Badges</b> — 6 schematic layouts, green split outlines, Reset Split, and group/name/IP frame headers.</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/images/02-ssh-explorer-ai.png" alt="SSH Terminal, SFTP Explorer, and Opt-in AI Assistant with Command Confirmation" /><br />
      <sub><b>SSH Terminal + SFTP Explorer + Opt-in AI</b> — light-green active tab, live directory sync, layout-aware cursor, and confirmed AI commands.</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/images/03-file-manager.png" alt="Dual-Pane Cross-Protocol File Manager" /><br />
      <sub><b>Dual-Pane Cross-Protocol File Manager</b> — Local, SFTP, SCP, FTP/FTPS, SMB, NFS, and S3 with native Drag &amp; Drop.</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/images/04-code-editor.png" alt="Code Editor with Rust Syntax Highlighting, Markdown/JSON/Diff Views, and Floating Regex Find/Replace" /><br />
      <sub><b>Code Editor &amp; Floating Regex Find/Replace</b> — syntax highlighting, Markdown preview, JSON tree, Diff view, and remote <code>sudo</code>/<code>doas</code> save.</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/images/07-network-topology-3d.png" alt="Unified Native 3D Network Topology with Open-Port Severity Coloring and Host Inspector" /><br />
      <sub><b>Unified Native 3D Network Topology</b> — multi-subnet 3D graph, severity-colored open-port nodes, host inspector, and XLSX export.</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/images/05-network-ping.png" alt="Multi-Host Ping Monitor with Live RTT Charts" /><br />
      <sub><b>Multi-Host Ping Monitor &amp; Live RTT Charts</b> — concurrent latency monitoring, packet loss tracking, and CSV export.</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/images/09-troy-disk-auditor.png" alt="Built-in Troy Disk Auditor Sunburst Map, Owner Filter, and Collector Dock" /><br />
      <sub><b>Built-in Troy Disk Auditor</b> — interactive sunburst map across Local, SMB, SSH, SFTP, FTP/FTPS, and S3 with owner filters and cross-protocol ZIP64 Backup.</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/images/10-troy-ssh-scanning.png" alt="Built-in Troy Disk Auditor Live Remote SSH-exec Scanning" /><br />
      <sub><b>Troy Disk Auditor — Live Remote Scanning</b> — high-speed streaming SSH/SFTP/FTP/S3 analysis with live throughput and instant Stop &amp; Show.</sub>
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/images/08-ai-agent-control.png" alt="Opt-in External AI Agent Control with MCP, CLI, AccessKit, and Live Audit Log" width="860" /><br />
  <sub><b>Opt-in External AI Agent Control</b> — fail-closed MCP/CLI/AccessKit automation with read-only default, secret redaction, and live audit logging.</sub>
</p>

---

## Supported Protocols & Capabilities

| Category | Supported Protocols & Features |
|---|---|
| **SSH & Terminal Workspace** | • **Engines & Auth:** `libssh2` + full OpenSSH SFTP (`ssh -s sftp`) & KEX diagnostics; **unified auto-reconnect** with jittered backoff, flap protection & OS-level TCP keepalive; **native PIV smart card SSH over PC/SC** (RSA-2048/3072/4096, ECDSA P-256/P-384, Ed25519, slot selection, Vault-isolated PIN, post-`PK_OK` touch confirmation); **`Prefer SSH agent first`** profile option with automatic system agent fallback; Jump Hosts, SOCKS5/HTTP proxies, and **adaptive VPN-bypass routing**.<br>• **Multi-Pane, Telemetry & Visual Identity:** **Interactive schematic split layouts** (6 presets via tab long-press or context menu, sector drag-and-drop, **grouped dark-green split-tab frame with one-click cancel**, pinned-tab layout persistence), **Processes & Telemetry window** (2×4 Braille charts for CPU, RAM/SWAP, Disk R/W, Net/Tunnel RX/TX, sortable/filterable process table, `SIGTERM`/`SIGKILL` confirmation), **tile-based Tools launcher & left-rail active-tools taskbar**, **light-green active tab fill**, **SSH top-right frame identity** (`group, name, IP` with Streamer Mode masking), and **Tear-off session windows**.<br>• **Productivity & Safety:** Low-latency batched rendering with interactive SSH input priority; **hardened SSH `Ctrl+C` & arrow-key handling** (`bash` bootstrap upgrade, `DECCKM` reset, console control guard); **1-second hold or fast double-tap `Shift`/`Alt` quick submenus** (**Passwords** `Shift+1`–`9` & **Command History** `Alt+1`–`9`); **keyboard-layout color indicator** on terminal cursor & password/Vault borders (green = English, orange = other); inline per-group **`+`** creation; real authenticated SSH tests; global toggleable SSH monitoring; **Smart Paste Guard**; **`PROD`/`STG`/`LAB`** environment barriers; regex **Output Highlighting** & rule editor; **`OSC 8`** links & **`OSC 133`** shell blocks; built-in **`ZMODEM`** (`sz`/`rz`); **`ssh-copy-id`**; staged **`Run on N Hosts`**; Session Log recording & TXT/HTML export; **`Ctrl+K` Command Palette**; Local Shell (PowerShell, cmd, WSL, bash/zsh), WinRM reconnect, Telnet, and Serial/COM. |
| **Remote Desktop** | • **RDP (IronRDP on Windows & Linux):** Live selectable connection log terminal, **TLS 1.2 compatibility fallback**, automatic session recovery, real authenticated connection tests & reachability ping markers, confirmed NLA-free retry & failure diagnostics, multi-monitor, clipboard control, drive & USB redirection, Entra ID / AAD, Touch & Relative Mouse, audio, smart-card logon, RD Gateway, and `.rdp` import/export.<br>• **VNC (RFB):** Native client with **2K/4K Tight Solid/JPEG incremental rendering**, non-blocking auto-reconnect overlay, clipboard synchronization, and fullscreen mode. |
| **Built-in Troy Disk Auditor** | • **Interactive Sunburst Disk Analyzer (`v0.12.0`, Apache-2.0):** Visualizes disk space usage across **Local drives, SMB/UNC, SSH, SFTP, FTP/FTPS, and S3** directly inside QUASAR with full sunburst & 8-category legend parity, **full Linux Btrfs subvolume scanning** (local & remote SSH), subfolder rescan (`F5`), deferred owner indexing, 6-language localization, and `75%–175%` DPI scaling.<br>• **How to Launch:** Click the full-color **Troy Disk Auditor** icon on the toolbar in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.<br>• **Cross-Protocol Operations:** Zero-temp streaming **ZIP64 Backup** with descriptive naming (`<Name>_TroyBackup_<date>_<time>.zip`), cross-protocol Copy, verified Move, Collector dock, Quick Preview, and 10-second Orbital Fuse Delete with remote delete retry. |
| **File Transfer & Explorer** | • **Integrated SSH Explorer:** Shared-session directory tree, sortable **File Type** column before Size, **bidirectional Permissions dialog** (octal ↔ checkboxes ↔ symbolic), follow-terminal sync, resumable transfers, single-card batch Drag & Drop tasks with a green **DONE. Close** completion button, **interactive SFTP conflict cards**, *Open terminal here*, and inline error banners.<br>• **Dual-Pane File Manager:** Local Disk, SSH/SFTP, SCP, **self-healing FTP/FTPS** (`421` auto-reconnect, `REST`/`MDTM` resume, one-click plain-FTP retry), **SMB/network shares**, NFS, and **self-healing virtualized S3 / S3-compatible object storage** (`Range`/`If-Match` resume, in-place STS token refresh) with server-to-server copy, two-layer progress tracking, recursive search, archive handling, and bidirectional native Drag & Drop (Windows, GNOME/Wayland, X11). |
| **Code & Text Editor** | • Syntax highlighting (`syntect` / `two-face`), **Markdown preview**, **JSON tree**, **Diff view**, and **Large Log viewer**.<br>• Floating regex **Find & Replace** (case, whole word, regex), JSON/XML formatting, undo/redo, and multi-stage **`sudo` / `doas` remote file save** & **`0600 root` reading**. |
| **Network Diagnostics** | • **Unified Native 3D Network Topology** across Windows & Linux (multi-layer discovery, VPN/proxy catch-all guard, severity-colored open-port nodes with Name + IP labels, host inspector drawer, and XLSX export).<br>• **Traceroute** with 5pt red route map (WebView2 on Windows, native OSM view on Linux), **multi-host Ping monitor** with RTT charts & CSV export, **TCP port scanner**, **Wake-on-LAN**, searchable sortable **Error Logs** with zoomable copy-on-select details, and full IPv6 support. |
| **Local Servers & Automation** | • Built-in **SFTP/SSH, HTTP, TFTP, VNC, and NFS** local servers; **Snippets** library; terminal **macro** recording & replay; and **SSH port-forwarding tunnels**. |
| **Optional AI Assistant & Agent Control** | • Unified under **Settings → AI** and **disabled by default (`fail-closed`)**.<br>• **Built-in SSH AI Assistant:** Per-session consent, local loopback Chat Completions HTTP inference servers & HTTPS APIs, programmatic secret masking, full **64 KiB replies**, safe failed-question retry, parallel-tab history persistence, editable **Task goal**, and explicit confirmation for shell commands & **`ui_action`** proposals (including direct remote file open in editor).<br>• **Four-Level External AI Agent Control:** Local stdio MCP server (**`quasar-terminal mcp`**, 23 tools & 4 resources), direct CLI (**`quasar-terminal ctl`**, 14 subcommands), native **AccessKit** (Windows UIA & Linux AT-SPI2) with locale-independent `automation_id` controls, **Set-of-Mark redacted screenshots**, in-app **AI Agent Guide**, and bundled `AI-AGENT-GUIDE.md` & `llms.txt`. |
| **Security, Enterprise & Platforms** | • **Security & Governance:** Offline encrypted Password Vault with OS key storage, automated backups, **Named Vault Credentials**, **`known_hosts`** manager, **Streamer Mode**, **Confirmations & Remembered Decisions** center, and read-only **Enterprise Policy** (Windows ADMX/GPO & Linux `/etc/quasar-terminal/policy.json`).<br>• **Platforms & UX:** Windows x64 (**standalone native GUI installer `setup.exe` with real-time animated quasar sidebar**, Portable ZIP, Direct3D 12 / WARP / Glow, native window tiling), Linux x86_64 (native Wayland clipboard/DnD/AT-SPI2, X11, system tray, Fedora RPM/COPR, `.deb`, AppImage, Homebrew, Nix Flake), external session importers & `ssh_config`, locale-independent in-app updates with **web-style What's New modal** & `UPDATE` log, **Minimalist zero-repaint mode**, **75%–175% DPI scaling**, and **6 UI languages**. |

---

## Key Highlights

### Unified SSH Terminal, Telemetry, Splits & SFTP Explorer
A single SSH connection powers the high-throughput terminal, the side **SSH Explorer** panel (with bidirectional octal/checkbox/symbolic Permissions), and the independent **Processes & Telemetry** window with 2×4 Braille charts (CPU, RAM/SWAP, Disk R/W, Net/Tunnel RX/TX) and `SIGTERM`/`SIGKILL` confirmation. Sessions stay resilient through **unified auto-reconnect** with OS-level TCP keepalive and automatic `.bak` profile snapshots. Organize workspaces with **grouped schematic split layouts** (6 presets via tab long-press or context menu, drag-and-drop into sectors, dark-green split-tab grouping frame with one-click cancel, light-green active tab highlight, pinned-tab persistence), a **tile-based Tools launcher & left-rail active-tools taskbar**, and the **SSH top-right frame badge** (`group, name, IP` with Streamer Mode masking). Authenticate with **native PIV smart cards over PC/SC** or prioritize the **system SSH agent** per profile, use **`Shift`/`Alt` quick submenus** (**Passwords** `Shift+1`–`9` & **Command History** `Alt+1`–`9`), and protect production hosts with **Smart Paste Guard**, **`PROD`/`STG`/`LAB` barriers**, **`ZMODEM`**, **`Run on N Hosts`**, **Tear-off windows**, and **`Ctrl+K` Command Palette**.

### Built-in Troy Disk Auditor (`v0.12.0` — Local, SMB, SSH, SFTP, FTP/FTPS, S3)
Inspect disk usage visually with an interactive sunburst map, 8-category file-type legend card, full Linux Btrfs subvolume scanning (local & remote SSH), subfolder rescan (`F5`), and deferred owner indexing, and run cross-protocol Copy, zero-temp streaming ZIP64 Backup, verified Move, or Delete across **Local drives, SMB/UNC, SSH, SFTP, FTP/FTPS, and S3** without leaving QUASAR. **Launch it anytime** from the full-color **Troy Disk Auditor** icon on the toolbar in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.

### Dual-Pane Cross-Protocol File Manager
Manage files across **Local Disk, SSH/SFTP, SCP, FTP/FTPS, SMB, NFS, and S3 / S3-compatible object storage** in two independent panes with a sortable **File Type** column before Size, reachability ping dots across all saved connection types, and predictable child-window stacking. Run direct server-to-server copies with single-card batch Drag & Drop progress tracking and a green **DONE. Close** completion button, interactive SFTP conflict cards, recursive search, and native Drag & Drop across Windows, Linux GNOME/Wayland (`wl_data_device`), and X11 (`XDND v5`).

### Built-in Code Editor, 3D Network Topology & Error Logs
Edit local and remote configurations directly with `syntect`/`two-face` syntax highlighting, **Markdown preview**, **JSON tree**, **Diff view**, floating regex Find & Replace, JSON/XML formatting, and a multi-stage **`sudo` / `doas`** remote save pipeline (including privileged `0600 root` reading). Map networks in a unified native **3D Network Topology** across Windows and Linux with severity-colored open-port nodes (emerald/orange/red), Name + IP labels, an interactive host inspector, and XLSX export; trace routes on a live OpenStreetMap canvas with bold 5pt red paths; monitor multi-host Ping RTT charts; and diagnose connection issues in a sortable, searchable **Error Log** table with zoomable, select-to-copy details.

### Privacy-Preserving Optional AI Assistant
The built-in AI assistant makes **zero network requests** unless explicitly enabled and approved for a specific SSH session. Connect it to a local loopback Chat Completions HTTP inference server or an external HTTPS API provider. Sensitive output is masked programmatically before transmission, replies preserve up to 64 KiB with editable **Task goal** continuity, and every proposed shell command or `ui_action` requires explicit user review and confirmation.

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
| **Linux & Wayland** | First-class Linux support + native Wayland DnD, clipboard & AT-SPI2 | XWayland or webview wrapper | Often Windows-only or limited Linux support |
| **AI & Automation** | Opt-in local MCP (23 tools), CLI, AccessKit & redacted SoM | Limited or cloud-coupled | Rarely open or scriptable locally |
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
- **Windows x64 (Native Installer — recommended):** Download and run `QUASAR-<version>-win64-setup.exe` from [GitHub Releases](https://github.com/qzartec/quasar/releases) for guided installation with a real-time animated quasar sidebar, Start Menu/Desktop shortcuts, Windows Installed apps registration (`uninstall.exe` preserves your profile and Vault), SHA-256 verification, and seamless in-app auto-updates (supports `--silent`).
- **Windows x64 (Portable ZIP):** Download `QUASAR-<version>-win64.zip` from [GitHub Releases](https://github.com/qzartec/quasar/releases), extract, and launch `QUASAR.exe` (pass `--portable` for portable profile storage).
- **Fedora Linux x86_64 ([COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — recommended, Fedora 43–45 with automatic `dnf` updates):**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64 (Direct RPM — one-line install/upgrade):**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.44.0-1.fc45/quasar-terminal-6.44.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64 (`.deb` package):**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.44.0-1.fc45/quasar-terminal_6.44.0_amd64.deb
  sudo apt install ./quasar-terminal_6.44.0_amd64.deb
  ```
- **Linux x86_64 (Universal AppImage — Ubuntu, Debian, Mint, Arch, Fedora):**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.44.0-1.fc45/QUASAR-Terminal-6.44.0-x86_64.AppImage
  chmod +x QUASAR-Terminal-6.44.0-x86_64.AppImage
  ./QUASAR-Terminal-6.44.0-x86_64.AppImage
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
- **OS-backed secret storage:** encrypted local vault integrated with Windows DPAPI / Credential Manager and Linux Secret Service (`keyring`), with automated backups and Enterprise Policy governance (Windows ADMX/GPO & Linux JSON).
- **Complete compliance artifacts:** release packages ship with `THIRD-PARTY-NOTICES.txt`, a CycloneDX SBOM (`sbom.cdx.json`), and required MPL-2.0 dependency source archives. No required GPL/AGPL/LGPL dependencies; source-built OpenH264 is excluded.
- **Vulnerability reporting:** see [SECURITY.md](SECURITY.md).

---

## Frequently Asked Questions

**Is QUASAR Terminal free for commercial and enterprise use?**  
Yes. QUASAR Terminal is free and open source under the Apache License 2.0, with no session limits, paid tiers, or per-seat fees for individuals or organizations.

**Does QUASAR Terminal send telemetry or require an account?**  
No. It runs entirely locally without registration or background telemetry. External requests are made only when you initiate a connection or explicitly opt into an online feature (such as map tiles or an AI provider).

**Which platforms and display servers are supported?**  
QUASAR Terminal runs natively on Windows x64 (Direct3D 12 / WARP / Glow) and Linux x86_64, including native Wayland clipboard, Drag & Drop, and AT-SPI2 accessibility support alongside X11.

**Can I use a local LLM or external AI agent (MCP) safely?**  
Yes. Both the built-in SSH AI assistant and External AI Agent Control (`quasar-terminal mcp` / `ctl`) are disabled by default under **Settings → AI**. The AI assistant works with local loopback Chat Completions HTTP servers and HTTPS APIs with secret masking and command confirmation; External Agent Control starts in read-only mode, isolates Password Vault and auth windows, and logs all actions.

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
