<div align="center">

<img src="../../assets/codebase-256.png" alt="QUASAR Terminal Logo" width="112" height="112" />

# QUASAR Terminal

**Schneller, nativer Rust-Arbeitsbereich für SSH/SFTP, RDP, VNC, Dateiverwaltung, Code-Bearbeitung und Netzwerkdiagnose.**

Kostenlos und Open Source für Privatpersonen und Unternehmen — ohne Browser-Laufzeit, kein Konto, keine Paywall, keine Telemetrie.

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

- **SSH + SSH Explorer:** Hochreaktives Terminal und Dateibaum über eine SSH-Sitzung, interaktive schematische Split-Layouts (6 Layouts per Langdruck oder Kontextmenü, Drag & Drop in Sektoren, hellgrüner Hintergrund des aktiven Tabs, grüne Hervorhebung aktiver Split-Tabs und Speicherung angehefteter Split-Layouts), SSH-Verbindungskopf (Gruppe, Name, IP mit Streamer-Mode-Maskierung) oben rechts am Terminalrahmen, gehärtete `Ctrl+C`- und Pfeiltasten-Verarbeitung (`bash`-Upgrade, `DECCKM`-Reset, Konsolenschutz), native PIV-Smartcard-SSH-Anmeldung über PC/SC (Slot-Auswahl, isolierte PIN und Berührungsbestätigung), Profiloption „SSH-Agent zuerst verwenden“ mit automatischem System-Agent-Fallback, Schnell-Untermenüs durch 1-Sekunden-Halten oder schnelles Doppeltippen auf `Shift` (Passwörter, `Shift+1..9`) und `Alt` (Befehlsverlauf, `Alt+1..9`), Tastaturlayout-Anzeige am Cursor und an Passwort-/Vault-Feldern (Grün für Englisch, Orange für andere Layouts), schnelles Hinzufügen pro Gruppe per `+`-Taste, echte SSH-Verbindungstests mit Vault-Speicherabfrage, globaler SSH-Monitoring-Schalter in der kompakten Statusleiste, Smart Paste Guard, `PROD`/`STG`/`LAB`-Umgebungsmarkierungen, Ausgabehervorhebung, `OSC 8`/`OSC 133`, integriertes `ZMODEM`, `ssh-copy-id`, gestuftes `Run on N Hosts`, Auto-Logging & HTML/TXT-Export, abdockbare Fenster (`Tear-off`), Befehlspalette `Ctrl+K`, vollständiges OpenSSH-SFTP (`ssh -s sftp`) und natives Drag & Drop (Windows, GNOME/Wayland, X11).
- **RDP & VNC (Windows & Linux):** Live-RDP-Verbindungsprotokoll-Terminal (markier- und kopierbar bei Fehlern), TLS-1.2-Kompatibilitäts-Fallback, echte Verbindungstests & Ping-Erreichbarkeitsanzeigen auf RDP-Karten, Fehlerdiagnose & bestätigter NLA-Neustart, Multi-Monitor, Zwischenablage-Steuerung, Laufwerks- und USB-Weiterleitung, Entra ID, Touch & Relative Mouse, Audio, Smartcard-Anmeldung, RD-Gateway, `.rdp`-Import/Export sowie VNC (RFB) mit Zwischenablagesynchronisierung und Vollbild.
- **Zwei-Fenster-Dateimanager:** Unabhängige Endpunkte (Lokal, SSH/SFTP, FTP/FTPS, SMB, NFS, S3), Server-zu-Server-Kopieren, zweistufiger Fortschrittsbalken, rekursive Suche und natives Drag & Drop unter Windows, GNOME/Wayland und X11.
- **Code-Editor & Fehlerprotokoll:** Syntaxhervorhebung (`syntect`/`two-face`), Suchen & Ersetzen mit Regex, JSON/XML-Formatierung, mehrstufige `sudo`/`doas`-Remote-Speicherung & `0600 root`-Lesen sowie ein durchsuch- und sortierbares Fehlerprotokoll mit zoombaren Details und Kopieren bei Auswahl.
- **Netzwerktopologie, Traceroute & lokale Server:** Einheitliche native 3D-Topologie unter Windows & Linux mit VPN-Catch-All-Schutz, Port-Farbcodierung (Orange/Rot) und Name+IP-Beschriftung, Traceroute-Karte (5 pt rote Linie, nativ unter Linux), Multi-Host-Ping-Monitor mit RTT-Diagrammen & CSV-Export, Port-Scanner, Wake-on-LAN, IPv6 und integrierte SFTP/HTTP/TFTP/VNC/NFS-Server.
- **In-App-Updates, KI-Steuerung, Vault, Richtlinien & 6 Oberflächensprachen:** Nativer Windows-Installer `setup.exe` mit animierter Seitenleiste und In-App-Updates (Windows-Installer/ZIP, Fedora RPM, `.deb`, AppImage) mit Web-Style-Changelog und `UPDATE`-Protokoll; einheitliches Untermenü **Einstellungen → KI** für den optionalen SSH-KI-Assistenten (Antworten bis 64 KiB, bestätigte `ui_action`-Aktionen inkl. direktem Öffnen entfernter Dateien im Editor, sicherer Wiederholungslauf, bearbeitbares Aufgabenziel) sowie vierstufige Opt-in-Steuerung für externe KI-Agenten; Zentrale „Bestätigungen & gemerkte Entscheidungen“, benannte Vault-Zugangsdaten, `known_hosts`-Manager, schreibgeschützter Enterprise-Policy-Modus, Sitzungs-Importer & `ssh_config`, Grafikmodi (`LowPower`/`Software` Direct3D 12 WARP/`HighPerformance`), minimalistischer Modus (`0` Leerlauf-Repaints); English, Deutsch, Español, Français, 简体中文, Русский (DPI-Skalierung 75–175 %).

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
- **Windows x64 (Nativer Installer — empfohlen):** Laden Sie `QUASAR-<Version>-win64-setup.exe` unter [GitHub Releases](https://github.com/qzartec/quasar/releases) herunter und starten Sie den Installer (Startmenü-/Desktop-Verknüpfungen, Registrierung unter „Installierte Apps“ mit `uninstall.exe` ohne Löschung von Profil/Vault, SHA-256-Prüfung, nahtlose In-App-Updates, `--silent`).
- **Windows x64 (Portable ZIP):** Laden Sie `QUASAR-<Version>-win64.zip` unter [GitHub Releases](https://github.com/qzartec/quasar/releases) herunter, entpacken Sie das Archiv und starten Sie `QUASAR.exe`.
- **Fedora Linux x86_64 ([COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — empfohlen, Fedora 43–45, automatische `dnf`-Updates):**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64 (Direktes RPM):**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal-6.42.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64 (`.deb`-Paket):**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal_6.42.0_amd64.deb
  sudo apt install ./quasar-terminal_6.42.0_amd64.deb
  ```
- **Linux x86_64 (Universelles AppImage — Ubuntu, Debian, Mint, Arch, Fedora):**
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
