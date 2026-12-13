<div align="center">

<img src="../../assets/codebase-256.png" alt="QUASAR Terminal Logo" width="112" height="112" />

# QUASAR Terminal

**Espace de travail natif en Rust pour SSH/SFTP, RDP, VNC, gestion de fichiers, édition de code et diagnostic réseau.**

Gratuit et open source pour un usage personnel et professionnel — sans Electron, sans compte, sans abonnement et sans télémétrie.

[English](../../README.md) | [Deutsch](README.de.md) | [Español](README.es.md) | **Français** | [简体中文](README.zh-CN.md) | [Русский](README.ru.md)

<br />

<img src="../../docs/images/quasar-demo.gif" alt="Démonstration de QUASAR Terminal" width="900" />

</div>

---

## Captures d'écran

<p align="center">
  <img src="../../docs/images/01-workspace-map.png" alt="Espace de travail et carte des serveurs" width="860" /><br />
  <sub><b>Espace de travail et carte des serveurs</b> — connexions enregistrées avec topologie interactive.</sub>
</p>

<table>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/02-ssh-explorer-ai.png" alt="Terminal SSH, Explorateur SFTP et Assistant IA" /><br /><sub><b>Terminal SSH + Explorateur SFTP + IA optionnelle</b></sub></td>
    <td align="center" width="50%"><img src="../../docs/images/03-file-manager.png" alt="Gestionnaire de fichiers à double panneau" /><br /><sub><b>Gestionnaire de fichiers à double panneau</b></sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/04-code-editor.png" alt="Éditeur de code et Rechercher/Remplacer" /><br /><sub><b>Éditeur de code et Rechercher/Remplacer</b></sub></td>
    <td align="center" width="50%"><img src="../../docs/images/05-network-ping.png" alt="Moniteur Ping multi-hôtes" /><br /><sub><b>Moniteur Ping multi-hôtes et graphiques RTT</b></sub></td>
  </tr>
</table>

---

## Pourquoi QUASAR Terminal ?

- **Performance native en Rust :** démarrage instantané, réveil d'interface piloté par événements et charge CPU/GPU quasi nulle au repos.
- **Tout-en-un dans une seule fenêtre :** SSH/SFTP/SCP, RDP (IronRDP), VNC, FTP/FTPS, SMB/NFS, S3, terminaux locaux, ports série, tunnels, macros et outils réseau.
- **100 % gratuit pour les particuliers et les entreprises :** licence Apache-2.0, nombre illimité de sessions, sans compte cloud et sans télémétrie.
- **Sécurité par conception :** coffre-fort chiffré adossé au système (Windows DPAPI / Credential Manager, Linux Secret Service). L'assistant IA est désactivé par défaut et nécessite un consentement explicite par session SSH.

## Fonctionnalités clés

- **SSH + SSH Explorer :** session SSH unique pour le terminal et l'explorateur de fichiers, keepalive automatique (20 s), routage adaptatif avec contournement VPN mémorisé par serveur, sous-menus rapides en maintenant `Shift` (Mots de passe, `Shift+1..9`) ou `Alt` (Historique des commandes, `Alt+1..9`) pendant 0,5 s, glisser-déposer (Windows, GNOME/Wayland, X11) avec retours d'erreur clairs, synchronisation de répertoire, hôtes de rebond et proxies.
- **RDP & VNC (Windows & Linux) :** multi-écrans, contrôle du presse-papiers, redirection de lecteurs et USB, Entra ID, tactile et souris relative, audio, carte à puce, passerelle RD et import/export `.rdp`.
- **Gestionnaire de fichiers à double panneau :** endpoints indépendants (Local, SSH/SFTP, FTP/FTPS, SMB, NFS, S3), copie serveur-à-serveur, progression à deux niveaux, recherche récursive et glisser-déposer natif sous Windows, GNOME/Wayland et X11.
- **Éditeur de code & journal d'erreurs :** coloration syntaxique (`syntect`/`two-face`), Rechercher & Remplacer avec regex, formatage JSON/XML, sauvegarde distante multi-étapes avec `sudo`/`doas` et lecture `0600 root`, et tableau d'erreurs triable avec recherche, zoom persistant et copie à la sélection.
- **Topologie réseau, Traceroute et serveurs locaux :** topologie 3D native unifiée sous Windows et Linux avec garde VPN/proxy, nœuds colorés selon la criticité des ports (orange/rouge) étiquetés Nom + IP, carte Traceroute en ligne rouge 5 pt (rendu natif Linux), moniteur Ping avec graphiques RTT et CSV, scanner de ports, Wake-on-LAN, IPv6 et serveurs locaux SFTP/HTTP/TFTP/VNC/NFS.
- **Mises à jour intégrées, coffre-fort résilient et 6 langues :** mises à jour indépendantes de la locale (Windows ZIP et Fedora RPM, y compris `-downgrade`) avec indicateur pulsant sans bordure, fenêtre « Nouveautés » au style web et journal complet du protocole `UPDATE` dans les journaux d'erreurs (copie en un clic) ; sauvegarde/restauration automatique du coffre-fort, transfert chiffré des connexions, télémétrie CPU SSH en direct et sélecteurs de fichiers de bureau ; English, Deutsch, Español, Français, 简体中文, Русский (mise à l'échelle DPI 75–250 %).

## Installation

- **Windows x64 (Scoop) :**
  ```powershell
  scoop bucket add qzartec https://github.com/qzartec/scoop-bucket
  scoop install qzartec/quasar-terminal
  ```
- **Windows x64 (`winget` — contrôles et CLA validés dans [microsoft/winget-pkgs#498404](https://github.com/microsoft/winget-pkgs/pull/498404), en attente de fusion) :**
  ```powershell
  winget install Qzartec.QuasarTerminal
  ```
- **Windows x64 (`Chocolatey` — contrôles automatiques validés sur [community.chocolatey.org](https://community.chocolatey.org/packages/quasar-terminal), en attente du modérateur) :**
  ```powershell
  choco install quasar-terminal
  ```
- **Windows x64 (ZIP portable) :** Téléchargez `QUASAR-<version>-win64.zip` depuis [GitHub Releases](https://github.com/qzartec/quasar/releases), extrayez-le et lancez `QUASAR.exe`.
- **Fedora Linux x86_64 ([COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — recommandé, Fedora 43–45, mises à jour automatiques `dnf`) :**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64 (RPM direct) :**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.37.0-1.fc45/quasar-terminal-6.37.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64 (paquet `.deb`) :**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.37.0-1.fc45/quasar-terminal_6.37.0_amd64.deb
  sudo apt install ./quasar-terminal_6.37.0_amd64.deb
  ```
- **Linux x86_64 (AppImage universel — Ubuntu, Debian, Mint, Arch, Fedora) :**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.37.0-1.fc45/QUASAR-Terminal-6.37.0-x86_64.AppImage
  chmod +x QUASAR-Terminal-6.37.0-x86_64.AppImage
  ./QUASAR-Terminal-6.37.0-x86_64.AppImage
  ```
- **Linux x86_64 (Homebrew) :**
  ```bash
  brew tap qzartec/tap && brew install quasar-terminal
  ```
- **Nix / NixOS (Flake) :**
  ```bash
  nix run github:qzartec/quasar
  ```
- **Linux (Flatpak / Flathub — manifeste prêt, en attente de validation) :** `io.github.qzartec.QuasarTerminal` ([qzartec/flathub](https://github.com/qzartec/flathub/tree/io.github.qzartec.QuasarTerminal)).

Compiler depuis les sources :

```bash
git clone https://github.com/qzartec/quasar.git
cd quasar
cargo build --release --locked
```

## Licence et attribution

Distribué sous licence **Apache License 2.0** — voir [LICENSE](../../LICENSE) et [NOTICE](../../NOTICE).  
Tout fork ou redistribution doit conserver les mentions d'attribution du fichier [NOTICE](../../NOTICE) conformément à la section 4(d) de la licence Apache-2.0.

Copyright © 2026 Andrey Filatov, Egor Filatov.
