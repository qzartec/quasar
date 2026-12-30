<div align="center">

<img src="../../assets/codebase-256.png" alt="QUASAR Terminal Logo" width="112" height="112" />

# QUASAR Terminal

**Espace de travail natif en Rust pour SSH/SFTP, RDP, VNC, dispositions scindées interactives, gestion de fichiers, Troy Disk Auditor intégré, édition de code, diagnostic réseau 3D et contrôle IA optionnel via MCP.**

Gratuit et open source pour un usage personnel et professionnel — sans moteur de navigateur, sans compte, sans abonnement et sans télémétrie.

[English](../../README.md) | [Deutsch](README.de.md) | [Español](README.es.md) | **Français** | [简体中文](README.zh-CN.md) | [Русский](README.ru.md)

<br />

<img src="../../docs/images/quasar-demo.gif" alt="Démonstration de QUASAR Terminal v6.42" width="900" />

</div>

---

## Captures d'écran

<p align="center">
  <img src="../../docs/images/01-workspace-map.png" alt="Espace de travail et carte animée des serveurs" width="860" /><br />
  <sub><b>Espace de travail et carte des serveurs</b> — connexions enregistrées par groupe avec création rapide et topologie quasar animée.</sub>
</p>

<table>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/06-split-layouts.png" alt="Dispositions scindées schématiques interactives et bandeaux SSH" /><br /><sub><b>Dispositions scindées interactives et bandeaux SSH</b> — 6 schémas, contour vert, réinitialisation et groupe/nom/IP.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/02-ssh-explorer-ai.png" alt="Terminal SSH, Explorateur SFTP et Assistant IA optionnel" /><br /><sub><b>Terminal SSH + Explorateur SFTP + IA optionnelle</b> — onglet actif vert clair, synchro dossier et confirmation des commandes.</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/03-file-manager.png" alt="Gestionnaire de fichiers à double panneau" /><br /><sub><b>Gestionnaire de fichiers à double panneau</b> — Local, SFTP, SCP, FTP/FTPS, SMB, NFS et S3 avec glisser-déposer natif.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/04-code-editor.png" alt="Éditeur de code avec coloration syntaxique, Markdown/JSON/Diff et Rechercher/Remplacer" /><br /><sub><b>Éditeur de code et Regex Rechercher/Remplacer</b> — coloration syntaxique, aperçu Markdown, arbre JSON, Diff et sauvegarde <code>sudo</code>/<code>doas</code>.</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/07-network-topology-3d.png" alt="Topologie réseau 3D native unifiée avec inspecteur d'hôte" /><br /><sub><b>Topologie réseau 3D native</b> — graphe 3D multi-sous-réseaux, sévérité des ports ouverts, inspecteur d'hôte et export XLSX.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/05-network-ping.png" alt="Moniteur Ping multi-hôtes avec graphiques RTT" /><br /><sub><b>Moniteur Ping multi-hôtes et graphiques RTT</b> — suivi simultané de la latence, des pertes et export CSV.</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/09-troy-disk-auditor.png" alt="Troy Disk Auditor intégré avec carte sunburst et collecteur" /><br /><sub><b>Troy Disk Auditor intégré</b> — carte sunburst interactive pour Local, SMB, SSH, SFTP, FTP/FTPS et S3 avec filtre propriétaires et sauvegarde ZIP64.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/10-troy-ssh-scanning.png" alt="Troy Disk Auditor — analyse SSH distante en direct" /><br /><sub><b>Troy Disk Auditor — analyse distante en direct</b> — analyse rapide en flux sur SSH/SFTP/FTP/S3 avec débit en direct et Stop &amp; Show.</sub></td>
  </tr>
</table>

<p align="center">
  <img src="../../docs/images/08-ai-agent-control.png" alt="Contrôle optionnel d'agents IA externes via MCP, CLI et AccessKit" width="860" /><br />
  <sub><b>Contrôle par agents IA externes (Opt-in)</b> — désactivé par défaut, lecture seule au démarrage, masquage des secrets et journal d'audit.</sub>
</p>

---

## Pourquoi QUASAR Terminal ?

- **Performance native en Rust :** démarrage instantané, réveil d'interface piloté par événements et charge CPU/GPU quasi nulle au repos.
- **Tout-en-un dans une seule fenêtre :** SSH/SFTP/SCP, RDP (IronRDP), VNC, FTP/FTPS, SMB/NFS, S3, terminaux locaux, ports série, tunnels, extraits, macros et outils réseau.
- **100 % gratuit pour les particuliers et les entreprises :** licence Apache-2.0, nombre illimité de sessions, sans compte cloud et sans télémétrie.
- **Sécurité par conception :** coffre-fort chiffré adossé au système (Windows DPAPI / Credential Manager, Linux Secret Service), politiques d'entreprise (Windows ADMX/GPO & Linux JSON), Streamer Mode et désactivation complète par défaut des fonctions IA et agents.

## Fonctionnalités clés

- **SSH + SSH Explorer + vues scindées + télémétrie :** terminal à faible latence et explorateur de fichiers sur une seule session SSH ; reconnexion automatique unifiée avec TCP keepalive système et sauvegardes automatiques `.bak` des profils ; fenêtre indépendante **Processus et télémétrie** (graphiques Braille 2×4 CPU, RAM/SWAP, Disque L/É, Réseau/Tunnel RX/TX, tableau triable et confirmation `SIGTERM`/`SIGKILL`) ; lanceur **Outils** en tuiles et barre d'outils actifs dans le rail gauche ; onglets scindés groupés dans un cadre vert foncé avec fermeture en un clic, onglet actif vert clair et bandeau d'identité SSH (groupe, nom, IP) ; dialogue bidirectionnel de permissions (octal ↔ cases ↔ symbolique) ; carte à puce PIV via PC/SC ; routage adaptatif contournant le VPN ; sous-menus rapides `Shift` (Mots de passe) et `Alt` (Historique) ; Smart Paste Guard ; étiquettes `PROD`/`STG`/`LAB` ; coloration regex avec éditeur de règles ; `OSC 8`/`OSC 133` ; `ZMODEM` ; `ssh-copy-id` ; `Run on N Hosts` ; journal de session & export TXT/HTML ; reconnexion WinRM ; fenêtres détachables ; palette `Ctrl+K` et OpenSSH SFTP.
- **Troy Disk Auditor intégré (`v0.12.0`) :** carte sunburst interactive avec légende à 8 catégories pour Local, SMB/UNC, SSH, SFTP, FTP/FTPS et S3, analyse complète des sous-volumes Btrfs sous Linux (local & SSH), réanalyse de sous-dossier (`F5`), indexation différée des propriétaires, sauvegarde ZIP64 en flux sans fichiers temporaires et opérations multi-protocoles.
- **RDP & VNC (Windows & Linux) :** terminal de journal RDP en direct, compatibilité TLS 1.2, reconnexion automatique, tests authentifiés et indicateurs ping, multi-écrans, redirection de lecteurs/USB, Entra ID, tactile et souris relative, audio, carte à puce, passerelle RD, import/export `.rdp` et VNC (RFB) avec rendu incrémental Tight 2K/4K, reconnexion non bloquante et plein écran.
- **Gestionnaire de fichiers à double panneau :** endpoints indépendants (Local, SSH/SFTP, SCP, FTP/FTPS auto-réparateur avec reprise `REST`/`MDTM`, SMB, NFS, S3 virtualisé avec `Range`/`If-Match` et rafraîchissement de jeton STS), colonne triable « Type », tâches groupées de glisser-déposer avec bouton vert « TERMINÉ. Fermer », copie serveur-à-serveur, recherche récursive, archives et glisser-déposer natif sous Windows, GNOME/Wayland et X11.
- **Éditeur de code & journal d'erreurs :** coloration syntaxique (`syntect`/`two-face`), **aperçu Markdown**, **arbre JSON**, **vue Diff**, lecteur de journaux volumineux, Rechercher & Remplacer avec regex, formatage JSON/XML, sauvegarde distante multi-étapes avec `sudo`/`doas` et lecture `0600 root`, et tableau d'erreurs triable avec recherche, zoom persistant et copie à la sélection.
- **Topologie réseau 3D, Traceroute et serveurs locaux :** topologie 3D native unifiée sous Windows et Linux avec garde VPN/proxy, nœuds colorés selon la criticité des ports (vert/orange/rouge), étiquettes Nom + IP, inspecteur d'hôte et export XLSX ; carte Traceroute en ligne rouge 5 pt (rendu natif Linux) ; moniteur Ping avec graphiques RTT et CSV ; scanner de ports ; Wake-on-LAN ; IPv6 et serveurs locaux SFTP/HTTP/TFTP/VNC/NFS.
- **Installateur, mises à jour, contrôle IA, coffre-fort, politiques et 6 langues :** installateur Windows natif `setup.exe` avec barre latérale animée en temps réel et mises à jour intégrées (installateur/ZIP Windows, Fedora RPM, `.deb`, AppImage) avec fenêtre « Nouveautés » au style web et journal `UPDATE` ; sous-menu unifié **Paramètres → IA** regroupant l'assistant SSH optionnel (réponses jusqu'à 64 Kio, `ui_action` confirmées avec ouverture directe de fichiers distants dans l'éditeur, relance sûre, objectif de tâche modifiable) et le contrôle externe par agents IA à quatre niveaux ; centre « Confirmations et décisions mémorisées », sauvegardes automatiques et identifiants nommés du coffre-fort, gestionnaire `known_hosts`, politique d'entreprise (ADMX/GPO & Linux JSON), importateurs de sessions & `ssh_config`, modes graphiques (`LowPower`/`Software` Direct3D 12 WARP/`HighPerformance`), mode minimaliste (`0` redessin au repos) ; 6 langues et mise à l'échelle DPI 75–175 %.

## Contrôle d'interface par agents IA (Opt-in)

QUASAR Terminal expose un contrôle d'interface à quatre niveaux pour agents IA (désactivé par défaut, fail-closed) dans **Paramètres → IA** : serveur MCP stdio (`quasar-terminal mcp`, 23 outils et 4 ressources), CLI (`quasar-terminal ctl`, 14 sous-commandes), arbres d'accessibilité natifs via AccessKit (Windows UIA / Linux AT-SPI2) et captures Set-of-Mark avec masquage opaque des secrets :
- [llms.txt](../../llms.txt) — index concis lisible par machine pour les agents IA.
- [AI-AGENT-GUIDE.md](../../AI-AGENT-GUIDE.md) — guide de démarrage rapide, configuration MCP, ordre d'appels recommandé et codes d'erreur.
- [docs/AI-AGENT-CONTROL.md](../../docs/AI-AGENT-CONTROL.md) — référence technique complète (23 outils MCP, 4 ressources, 14 commandes `ctl`, `automation_id`, `ui_action` et politiques).

## Installation

- **Windows x64 (Scoop) :**
  ```powershell
  scoop bucket add qzartec https://github.com/qzartec/scoop-bucket
  scoop install qzartec/quasar-terminal
  ```
- **Windows x64 (`winget` — contrôles et CLA validés dans [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs/pulls?q=is%3Apr+Qzartec.QuasarTerminal), en attente de fusion) :**
  ```powershell
  winget install Qzartec.QuasarTerminal
  ```
- **Windows x64 (`Chocolatey` — contrôles automatiques validés sur [community.chocolatey.org](https://community.chocolatey.org/packages/quasar-terminal), en attente du modérateur) :**
  ```powershell
  choco install quasar-terminal
  ```
- **Windows x64 (Installateur natif — recommandé) :** Téléchargez et exécutez `QUASAR-<version>-win64-setup.exe` depuis [GitHub Releases](https://github.com/qzartec/quasar/releases) pour une installation guidée avec barre latérale animée, raccourcis Menu Démarrer/Bureau, inscription dans Applications installées (`uninstall.exe` préserve le profil et le coffre-fort), vérification SHA-256 et mises à jour automatiques transparentes (`--silent` pris en charge).
- **Windows x64 (ZIP portable) :** Téléchargez `QUASAR-<version>-win64.zip` depuis [GitHub Releases](https://github.com/qzartec/quasar/releases), extrayez-le et lancez `QUASAR.exe`.
- **Fedora Linux x86_64 ([COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — recommandé, Fedora 43–45, mises à jour automatiques `dnf`) :**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64 (RPM direct) :**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.45.0-1.fc45/quasar-terminal-6.45.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64 (paquet `.deb`) :**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.45.0-1.fc45/quasar-terminal_6.45.0_amd64.deb
  sudo apt install ./quasar-terminal_6.45.0_amd64.deb
  ```
- **Linux x86_64 (AppImage universel — Ubuntu, Debian, Mint, Arch, Fedora) :**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.45.0-1.fc45/QUASAR-Terminal-6.45.0-x86_64.AppImage
  chmod +x QUASAR-Terminal-6.45.0-x86_64.AppImage
  ./QUASAR-Terminal-6.45.0-x86_64.AppImage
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
