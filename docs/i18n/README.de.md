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

Laden Sie die aktuelle Version unter [GitHub Releases](https://github.com/qzartec/quasar/releases) herunter (Windows x64 ZIP / Fedora Linux RPM) oder bauen Sie aus dem Quellcode:

```bash
git clone https://github.com/qzartec/quasar.git
cd quasar
cargo build --release --locked
```

## Lizenz & Urheberrecht

Lizenziert unter der **Apache License 2.0** — siehe [LICENSE](../../LICENSE) und [NOTICE](../../NOTICE).  
Bei jeder Weiterverbreitung oder jedem Fork muss der Hinweis in [NOTICE](../../NOTICE) gemäß Abschnitt 4(d) der Apache-2.0-Lizenz erhalten bleiben.

Copyright © 2026 Andrey Filatov, Egor Filatov.
