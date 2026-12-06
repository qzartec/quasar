<div align="center">

<img src="../../assets/codebase-256.png" alt="QUASAR Terminal Logo" width="112" height="112" />

# QUASAR Terminal

**Schneller, nativer Rust-Arbeitsbereich für SSH/SFTP, RDP, VNC, Dateiverwaltung, Code-Bearbeitung und Netzwerkdiagnose.**

Kostenlos und Open Source für Privatpersonen und Unternehmen — kein Electron, kein Konto, keine Paywall, keine Telemetrie.

[English](../../README.md) | **Deutsch** | [Español](README.es.md) | [Français](README.fr.md) | [简体中文](README.zh-CN.md) | [Русский](README.ru.md)

<br />

<img src="../../docs/images/quasar-demo.gif" alt="QUASAR Terminal Demo" width="900" />

</div>

---

## Screenshots

<p align="center">
  <img src="../../docs/images/01-workspace-map.png" alt="QUASAR Terminal Arbeitsbereich und Serverkarte" width="860" /><br />
  <sub><b>Arbeitsbereich &amp; Serverkarte</b> — gespeicherte Verbindungen mit interaktiver Topologie.</sub>
</p>

<table>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/02-ssh-explorer-ai.png" alt="SSH-Terminal, SFTP Explorer und KI-Assistent" /><br /><sub><b>SSH-Terminal + SFTP Explorer + KI-Assistent</b></sub></td>
    <td align="center" width="50%"><img src="../../docs/images/03-file-manager.png" alt="Zweifenster-Dateimanager" /><br /><sub><b>Zweifenster-Dateimanager</b></sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/04-code-editor.png" alt="Code-Editor mit Suchen und Ersetzen" /><br /><sub><b>Code-Editor &amp; Suchen/Ersetzen</b></sub></td>
    <td align="center" width="50%"><img src="../../docs/images/05-network-ping.png" alt="Multi-Host-Ping-Monitor" /><br /><sub><b>Multi-Host-Ping-Monitor &amp; RTT-Diagramme</b></sub></td>
  </tr>
</table>

---

## Warum QUASAR Terminal?

- **Native Rust-Leistung:** Sofortiger Start, ereignisgesteuertes UI-Aufwachen und nahezu 0 % CPU/GPU-Last im Leerlauf.
- **Alles in einem Fenster:** SSH/SFTP/SCP, RDP (IronRDP), VNC, FTP/FTPS, SMB/NFS, S3, lokale Terminals, serielle Schnittstellen, Tunnel, Makros und Netzwerkdiagnose.
- **100 % kostenlos für Privat- und Unternehmensnutzung:** Apache-2.0-Lizenz, unbegrenzte Sitzungen, kein Cloud-Zwang, keine Telemetrie.
- **Sicherheit ab Werk:** Verschlüsselter Passwort-Tresor mit OS-Integration (Windows DPAPI / Credential Manager, Linux Secret Service). Der optionale KI-Assistent ist standardmäßig deaktiviert und erfordert eine ausdrückliche Zustimmung pro SSH-Sitzung.

## Hauptfunktionen

- **SSH + SSH Explorer:** Eine SSH-Sitzung für Terminal und Dateibaum, Drag & Drop, automatische Verzeichnissynchronisierung, fortsetzbare Übertragungen, Auto-Reconnect, Live-CPU-Diagramm, Jump-Hosts und Proxys.
- **RDP & VNC:** Multi-Monitor, Zwischenablage-Steuerung, Laufwerksweiterleitung, Audio, Smartcard-Anmeldung, RD-Gateway und `.rdp`-Import/Export.
- **Zwei-Fenster-Dateimanager:** Unabhängige Endpunkte (Lokal, SSH/SFTP, FTP/FTPS, SMB, NFS, S3), Server-zu-Server-Kopieren, zweistufiger Fortschrittsbalken, rekursive Suche und natives Wayland Drag & Drop.
- **Integrierter Code-Editor:** Syntaxhervorhebung (`syntect`/`two-face`), Suchen & Ersetzen mit Regex, JSON/XML-Formatierung und `sudo`-Speicher-Fallback.
- **Netzwerktools & lokale Server:** Multi-Host-Ping-Monitor mit Diagrammen und CSV-Export, Traceroute mit Karte, Port-Scanner, Wake-on-LAN, vollständiges IPv6 sowie integrierte SFTP/HTTP/TFTP/VNC/NFS-Server.
- **6 Oberflächensprachen:** English, Deutsch, Español, Français, 简体中文, Русский (DPI-Skalierung 75–250 %).

## Installation

- **Windows x64 (Scoop):**
  ```powershell
  scoop bucket add qzartec https://github.com/qzartec/scoop-bucket
  scoop install qzartec/quasar-terminal
  ```
- **Windows x64 (`winget` — Prüfungen & CLA bestanden in [microsoft/winget-pkgs#498404](https://github.com/microsoft/winget-pkgs/pull/498404), wartet auf Merge):**
  ```powershell
  winget install Qzartec.QuasarTerminal
  ```
- **Windows x64 (`Chocolatey` — automatische Prüfungen bestanden auf [community.chocolatey.org](https://community.chocolatey.org/packages/quasar-terminal), wartet auf Freigabe):**
  ```powershell
  choco install quasar-terminal
  ```
- **Windows x64 (Portable ZIP):** Laden Sie `QUASAR-<Version>-win64.zip` unter [GitHub Releases](https://github.com/qzartec/quasar/releases) herunter, entpacken Sie das Archiv und starten Sie `QUASAR.exe`.
- **Fedora Linux x86_64 ([COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — empfohlen, Fedora 43–45, automatische `dnf`-Updates):**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64 (Direktes RPM):**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.29.0-1.fc45/quasar-terminal-6.29.0-1.fc45.x86_64.rpm
  ```
- **Linux x86_64 (Universelles AppImage — Ubuntu, Debian, Mint, Arch, Fedora):**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.29.0-1.fc45/QUASAR-Terminal-6.29.0-x86_64.AppImage
  chmod +x QUASAR-Terminal-6.29.0-x86_64.AppImage
  ./QUASAR-Terminal-6.29.0-x86_64.AppImage
  ```
- **Linux (Flatpak / Flathub — Manifest vorbereitet, Prüfung ausstehend):** `io.github.qzartec.QuasarTerminal` ([qzartec/flathub](https://github.com/qzartec/flathub/tree/io.github.qzartec.QuasarTerminal)).

Aus dem Quellcode bauen:

```bash
git clone https://github.com/qzartec/quasar.git
cd quasar
cargo build --release --locked
```

## Lizenz & Urheberrecht

Lizenziert unter der **Apache License 2.0** — siehe [LICENSE](../../LICENSE) und [NOTICE](../../NOTICE).  
Bei jeder Weiterverbreitung oder jedem Fork muss der Hinweis in [NOTICE](../../NOTICE) gemäß Abschnitt 4(d) der Apache-2.0-Lizenz erhalten bleiben.

Copyright © 2026 Andrey Filatov, Egor Filatov.
