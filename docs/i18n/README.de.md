<div align="center">

<img src="../../assets/codebase-256.png" alt="QUASAR Terminal Logo" width="112" height="112" />

# QUASAR Terminal

**Schneller, nativer Rust-Arbeitsbereich für SSH/SFTP, RDP, VNC, interaktive Split-Layouts, Dateiverwaltung, integrierten Troy Disk Auditor, Code-Bearbeitung, 3D-Netzwerkdiagnose und optionale MCP-KI-Steuerung.**

Kostenlos und Open Source für Privatpersonen und Unternehmen — ohne Browser-Laufzeit, kein Konto, keine Paywall, keine Telemetrie.

[English](../../README.md) | **Deutsch** | [Español](README.es.md) | [Français](README.fr.md) | [简体中文](README.zh-CN.md) | [Русский](README.ru.md)

<br />

<img src="../../docs/images/quasar-demo.gif" alt="QUASAR Terminal v6.42 Demo" width="900" />

</div>

---

## Screenshots

<p align="center">
  <img src="../../docs/images/01-workspace-map.png" alt="QUASAR Terminal Arbeitsbereich und animierte Serverkarte" width="860" /><br />
  <sub><b>Arbeitsbereich &amp; Serverkarte</b> — gespeicherte Verbindungen nach Gruppen mit Schnell-Erstellung und animierter Quasar-Topologie.</sub>
</p>

<table>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/06-split-layouts.png" alt="Interaktive schematische Split-Layouts und SSH-Rahmenköpfe" /><br /><sub><b>Interaktive Split-Layouts &amp; SSH-Rahmenköpfe</b> — 6 Layouts, grüne Split-Umrandung, Reset Split und Gruppe/Name/IP.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/02-ssh-explorer-ai.png" alt="SSH-Terminal, SFTP Explorer und optionaler KI-Assistent" /><br /><sub><b>SSH-Terminal + SFTP Explorer + KI-Assistent</b> — hellgrüner aktiver Tab, Verzeichnissynchronisierung und Befehlsbestätigung.</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/03-file-manager.png" alt="Zweifenster-Dateimanager" /><br /><sub><b>Zweifenster-Dateimanager</b> — Lokal, SFTP, SCP, FTP/FTPS, SMB, NFS und S3 mit nativem Drag &amp; Drop.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/04-code-editor.png" alt="Code-Editor mit Syntaxhervorhebung, Markdown/JSON/Diff und Regex-Suche" /><br /><sub><b>Code-Editor &amp; Regex-Suchen/Ersetzen</b> — Syntaxhervorhebung, Markdown-Vorschau, JSON-Baum, Diff und <code>sudo</code>/<code>doas</code>-Speicherung.</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/07-network-topology-3d.png" alt="Einheitliche native 3D-Netzwerktopologie mit Host-Inspektor" /><br /><sub><b>Native 3D-Netzwerktopologie</b> — Multi-Subnetz-3D-Graph, Port-Farbcodierung, Host-Inspektor und XLSX-Export.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/05-network-ping.png" alt="Multi-Host-Ping-Monitor mit RTT-Diagrammen" /><br /><sub><b>Multi-Host-Ping-Monitor &amp; RTT-Diagramme</b> — parallele Latenzüberwachung, Paketverlust und CSV-Export.</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/09-troy-disk-auditor.png" alt="Integrierter Troy Disk Auditor mit Sunburst-Diagramm und Sammler" /><br /><sub><b>Integrierter Troy Disk Auditor</b> — interaktive Sunburst-Karte für Lokal, SMB, SSH, SFTP, FTP/FTPS und S3 mit Besitzerfilter und ZIP64-Backup.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/10-troy-ssh-scanning.png" alt="Integrierter Troy Disk Auditor — Live-SSH-Scan" /><br /><sub><b>Troy Disk Auditor — Live-Remote-Scan</b> — schnelle Streaming-Analyse über SSH/SFTP/FTP/S3 mit Live-Durchsatz und Stop &amp; Show.</sub></td>
  </tr>
</table>

<p align="center">
  <img src="../../docs/images/08-ai-agent-control.png" alt="Optionale Steuerung externer KI-Agenten über MCP, CLI und AccessKit" width="860" /><br />
  <sub><b>Steuerung externer KI-Agenten (Opt-in)</b> — standardmäßig deaktiviert, Nur-Lese-Start, Schwärzung von Geheimnissen und Audit-Protokoll.</sub>
</p>

---

## Warum QUASAR Terminal?

- **Native Rust-Leistung:** Sofortiger Start, ereignisgesteuertes UI-Aufwachen und nahezu 0 % CPU/GPU-Last im Leerlauf.
- **Alles in einem Fenster:** SSH/SFTP/SCP, RDP (IronRDP), VNC, FTP/FTPS, SMB/NFS, S3, lokale Terminals, serielle Schnittstellen, Tunnel, Snippets, Makros und Netzwerkdiagnose.
- **100 % kostenlos für Privat- und Unternehmensnutzung:** Apache-2.0-Lizenz, unbegrenzte Sitzungen, kein Cloud-Zwang, keine Telemetrie.
- **Sicherheit ab Werk:** Verschlüsselter Passwort-Tresor mit OS-Integration (Windows DPAPI / Credential Manager, Linux Secret Service), Enterprise Policy (Windows ADMX/GPO & Linux JSON), Streamer Mode sowie standardmäßig vollständig deaktivierte KI- und Agentenfunktionen.

## Hauptfunktionen

- **SSH + SSH Explorer + Splits + Telemetrie:** Hochreaktives Terminal und Dateibaum über eine SSH-Sitzung; einheitliche automatische Wiederverbindung mit OS-TCP-Keepalive und automatischen `.bak`-Profil-Backups; eigenständiges Fenster **Prozesse & Telemetrie** (2×4-Braille-Diagramme für CPU, RAM/SWAP, Disk R/W, Net/Tunnel RX/TX, sortierbare Prozesstabelle, `SIGTERM`/`SIGKILL`-Bestätigung); Kachel-Werkzeugmenü & aktive Werkzeug-Taskleiste in der linken Leiste; gruppierte Split-Tabs im dunkelgrünen Rahmen mit Ein-Klick-Abbruch, hellgrüner aktiver Tab und SSH-Verbindungskopf (Gruppe, Name, IP); bidirektionaler Berechtigungsdialog (Oktal ↔ Checkboxen ↔ Symbolisch); native PIV-Smartcard-SSH-Anmeldung über PC/SC; adaptive VPN-Bypass-Routen; Schnell-Untermenüs per `Shift` (Passwörter, `Shift+1..9`) und `Alt` (Verlauf, `Alt+1..9`); Tastaturlayout-Anzeige; Smart Paste Guard; `PROD`/`STG`/`LAB`-Markierungen; Regex-Ausgabehervorhebung & Regeleditor; `OSC 8`/`OSC 133`; `ZMODEM`; `ssh-copy-id`; `Run on N Hosts`; Sitzungsprotokoll & TXT/HTML-Export; WinRM-Wiederverbindung; `Tear-off`-Fenster; Befehlspalette `Ctrl+K` und OpenSSH-SFTP.
- **Integrierter Troy Disk Auditor (`v0.12.0`):** Interaktive Sunburst-Karte mit 8-Kategorien-Legende für Lokal, SMB/UNC, SSH, SFTP, FTP/FTPS und S3, vollständiger Linux-Btrfs-Subvolume-Scan (lokal & SSH), Unterordner-Rescan (`F5`), verzögerte Besitzerindizierung, Streaming-ZIP64-Backup ohne temporäre Dateien sowie protokollübergreifendes Kopieren, Verschieben und Löschen.
- **RDP & VNC (Windows & Linux):** Live-RDP-Verbindungsprotokoll-Terminal, TLS-1.2-Kompatibilitäts-Fallback, automatische Wiederverbindung, echte Verbindungstests & Ping-Marker, Multi-Monitor, Laufwerks-/USB-Weiterleitung, Entra ID, Touch & Relative Mouse, Audio, Smartcard, RD-Gateway, `.rdp`-Import/Export sowie VNC (RFB) mit 2K/4K-Tight-Inkrementalrendering, nicht blockierendem Reconnect-Overlay und Vollbild.
- **Zwei-Fenster-Dateimanager:** Unabhängige Endpunkte (Lokal, SSH/SFTP, SCP, selbstheilendes FTP/FTPS mit `REST`/`MDTM`, SMB, NFS, virtualisiertes S3 mit `Range`/`If-Match`-Resume und STS-Token-Aktualisierung), sortierbare Spalte „Typ“, gebündelte Drag-&-Drop-Aufgaben mit grüner Schaltfläche „FERTIG. Schließen“, Server-zu-Server-Kopieren, rekursive Suche, Archive und natives Drag & Drop unter Windows, GNOME/Wayland und X11.
- **Code-Editor & Fehlerprotokoll:** Syntaxhervorhebung (`syntect`/`two-face`), **Markdown-Vorschau**, **JSON-Baum**, **Diff-Ansicht**, Großdatei-Logviewer, Suchen & Ersetzen mit Regex, JSON/XML-Formatierung, mehrstufige `sudo`/`doas`-Remote-Speicherung & `0600 root`-Lesen sowie ein durchsuch- und sortierbares Fehlerprotokoll mit zoombaren Details und Kopieren bei Auswahl.
- **3D-Netzwerktopologie, Traceroute & lokale Server:** Einheitliche native 3D-Topologie unter Windows & Linux mit VPN-Catch-All-Schutz, Port-Farbcodierung (Grün/Orange/Rot), Name+IP-Beschriftung, Host-Inspektor und XLSX-Export; Traceroute-Karte (5 pt rote Linie, nativ unter Linux); Multi-Host-Ping-Monitor mit RTT-Diagrammen & CSV-Export; Port-Scanner; Wake-on-LAN; IPv6 und integrierte SFTP/HTTP/TFTP/VNC/NFS-Server.
- **Installer, Updates, KI-Steuerung, Vault, Richtlinien & 6 Sprachen:** Nativer Windows-Installer `setup.exe` mit in Echtzeit animierter Quasar-Seitenleiste und In-App-Updates (Windows-Installer/ZIP, Fedora RPM, `.deb`, AppImage) mit Web-Style-Changelog und `UPDATE`-Protokoll; einheitliches Untermenü **Einstellungen → KI** für den optionalen SSH-KI-Assistenten (Antworten bis 64 KiB, bestätigte `ui_action`-Aktionen inkl. direktem Öffnen entfernter Dateien im Editor, sicherer Wiederholungslauf, bearbeitbares Aufgabenziel) sowie vierstufige Opt-in-Steuerung für externe KI-Agenten; Zentrale „Bestätigungen & gemerkte Entscheidungen“, automatische Vault-Backups & benannte Zugangsdaten, `known_hosts`-Manager, Enterprise-Policy-Modus (ADMX/GPO & Linux JSON), Sitzungs-Importer & `ssh_config`, Grafikmodi (`LowPower`/`Software` Direct3D 12 WARP/`HighPerformance`), minimalistischer Modus (`0` Leerlauf-Repaints); 6 Sprachen und DPI-Skalierung 75–175 %.

## KI-Agenten-Steuerung & Automatisierung (Opt-in)

QUASAR Terminal bietet eine standardmäßig deaktivierte (fail-closed) vierstufige Steuerung für KI-Agenten über **Einstellungen → KI**: lokaler stdio-MCP-Server (`quasar-terminal mcp`, 23 Werkzeuge & 4 Ressourcen), CLI (`quasar-terminal ctl`, 14 Unterbefehle), native Barrierefreiheitsbäume via AccessKit (Windows UIA / Linux AT-SPI2) und geschwärzte Set-of-Mark-Screenshots:
- [llms.txt](../../llms.txt) — kompakter maschinenlesbarer Index für KI-Agenten.
- [AI-AGENT-GUIDE.md](../../AI-AGENT-GUIDE.md) — Schnellstart-Leitfaden, MCP-Konfiguration, optimale Aufrufreihenfolge und Fehlerbehandlung.
- [docs/AI-AGENT-CONTROL.md](../../docs/AI-AGENT-CONTROL.md) — vollständige technische Referenz (23 MCP-Werkzeuge, 4 Ressourcen, 14 `ctl`-Befehle, `automation_id`, `ui_action` und Richtlinien).

## Installation

- **Windows x64 (Scoop):**
  ```powershell
  scoop bucket add qzartec https://github.com/qzartec/scoop-bucket
  scoop install qzartec/quasar-terminal
  ```
- **Windows x64 (`winget` — Prüfungen & CLA bestanden in [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs/pulls?q=is%3Apr+Qzartec.QuasarTerminal), wartet auf Merge):**
  ```powershell
  winget install Qzartec.QuasarTerminal
  ```
- **Windows x64 (`Chocolatey` — automatische Prüfungen bestanden auf [community.chocolatey.org](https://community.chocolatey.org/packages/quasar-terminal), wartet auf Freigabe):**
  ```powershell
  choco install quasar-terminal
  ```
- **Windows x64 (Nativer Installer — empfohlen):** Laden Sie `QUASAR-<Version>-win64-setup.exe` unter [GitHub Releases](https://github.com/qzartec/quasar/releases) herunter und starten Sie den Installer (animierte Quasar-Seitenleiste, Startmenü-/Desktop-Verknüpfungen, Registrierung unter „Installierte Apps“ mit `uninstall.exe` ohne Löschung von Profil/Vault, SHA-256-Prüfung, nahtlose In-App-Updates, `--silent`).
- **Windows x64 (Portable ZIP):** Laden Sie `QUASAR-<Version>-win64.zip` unter [GitHub Releases](https://github.com/qzartec/quasar/releases) herunter, entpacken Sie das Archiv und starten Sie `QUASAR.exe`.
- **Fedora Linux x86_64 ([COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — empfohlen, Fedora 43–45, automatische `dnf`-Updates):**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64 (Direktes RPM):**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.44.0-1.fc45/quasar-terminal-6.44.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64 (`.deb`-Paket):**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.44.0-1.fc45/quasar-terminal_6.44.0_amd64.deb
  sudo apt install ./quasar-terminal_6.44.0_amd64.deb
  ```
- **Linux x86_64 (Universelles AppImage — Ubuntu, Debian, Mint, Arch, Fedora):**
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
