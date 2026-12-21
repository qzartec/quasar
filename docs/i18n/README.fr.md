<div align="center">

<img src="../../assets/codebase-256.png" alt="QUASAR Terminal Logo" width="112" height="112" />

# QUASAR Terminal

**Espace de travail natif en Rust pour SSH/SFTP, RDP, VNC, gestion de fichiers, édition de code et diagnostic réseau.**

Gratuit et open source pour un usage personnel et professionnel — sans moteur de navigateur, sans compte, sans abonnement et sans télémétrie.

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

- **SSH + SSH Explorer :** terminal à faible latence et explorateur de fichiers sur une seule session SSH, dispositions scindées schématiques interactives (6 dispositions par appui long ou menu contextuel, glisser-déposer vers les secteurs, fond vert clair sur l'onglet actif, surbrillance verte des onglets scindés et persistance des onglets épinglés), bandeau d'identité SSH (groupe, nom et IP avec masquage Streamer Mode) en haut à droite du cadre du terminal, gestion renforcée de `Ctrl+C` et des touches fléchées en SSH (bascule `bash`, réinitialisation `DECCKM`, garde console), authentification SSH native par carte à puce PIV via PC/SC (sélection d'emplacement, code PIN isolé et confirmation tactile), option de priorité de l'agent SSH système avec bascule automatique, sous-menus rapides par maintien d'`1 s` ou double appui rapide sur `Shift` (Mots de passe, `Shift+1..9`) et `Alt` (Historique, `Alt+1..9`), indicateur de disposition clavier sur le curseur et les champs mot de passe/coffre-fort (vert pour l'anglais, orange pour les autres langues), bouton `+` par groupe pour ajouter rapidement une connexion, test de connexion SSH authentifié et sauvegarde proposée dans le coffre-fort, commutateur global de surveillance SSH dans la barre compacte, Smart Paste Guard, étiquettes `PROD`/`STG`/`LAB`, coloration de sortie par regex, `OSC 8`/`OSC 133`, `ZMODEM` intégré, `ssh-copy-id`, `Run on N Hosts`, journalisation automatique & export HTML/TXT, fenêtres détachables (`Tear-off`), palette de commandes `Ctrl+K`, SFTP complet sur OpenSSH (`ssh -s sftp`) et glisser-déposer natif (Windows, GNOME/Wayland, X11).
- **RDP & VNC (Windows & Linux) :** terminal de journal de connexion RDP en direct (sélectionnable et copiable en cas d'erreur), bascule de compatibilité TLS 1.2, test de connexion authentifié et indicateurs ping sur les cartes RDP, diagnostic et nouvelle tentative sans NLA confirmée, multi-écrans, contrôle du presse-papiers, redirection de lecteurs et USB, Entra ID, tactile et souris relative, audio, carte à puce, passerelle RD, import/export `.rdp` et VNC (RFB) avec synchronisation du presse-papiers et plein écran.
- **Gestionnaire de fichiers à double panneau :** endpoints indépendants (Local, SSH/SFTP, FTP/FTPS, SMB, NFS, S3), copie serveur-à-serveur, progression à deux niveaux, recherche récursive et glisser-déposer natif sous Windows, GNOME/Wayland et X11.
- **Éditeur de code & journal d'erreurs :** coloration syntaxique (`syntect`/`two-face`), Rechercher & Remplacer avec regex, formatage JSON/XML, sauvegarde distante multi-étapes avec `sudo`/`doas` et lecture `0600 root`, et tableau d'erreurs triable avec recherche, zoom persistant et copie à la sélection.
- **Topologie réseau, Traceroute et serveurs locaux :** topologie 3D native unifiée sous Windows et Linux avec garde VPN/proxy, nœuds colorés selon la criticité des ports (orange/rouge) étiquetés Nom + IP, carte Traceroute en ligne rouge 5 pt (rendu natif Linux), moniteur Ping avec graphiques RTT et CSV, scanner de ports, Wake-on-LAN, IPv6 et serveurs locaux SFTP/HTTP/TFTP/VNC/NFS.
- **Mises à jour, contrôle IA, coffre-fort, politiques et 6 langues :** installateur Windows natif `setup.exe` avec barre latérale animée et mises à jour intégrées (installateur/ZIP Windows, Fedora RPM, `.deb`, AppImage) avec fenêtre « Nouveautés » au style web et journal `UPDATE` ; sous-menu unifié **Paramètres → IA** regroupant l'assistant SSH optionnel (réponses jusqu'à 64 Kio, `ui_action` confirmées avec ouverture directe de fichiers distants dans l'éditeur, relance sûre, objectif de tâche modifiable) et le contrôle externe par agents IA à quatre niveaux ; centre « Confirmations et décisions mémorisées », identifiants nommés dans le coffre-fort, gestionnaire `known_hosts`, mode politique d'entreprise en lecture seule, importateurs de sessions & `ssh_config`, modes graphiques (`LowPower`/`Software` Direct3D 12 WARP/`HighPerformance`), mode minimaliste (`0` redessin au repos) ; English, Deutsch, Español, Français, 简体中文, Русский (mise à l'échelle DPI 75–175 %).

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
- **Windows x64 (Installateur natif — recommandé) :** Téléchargez et exécutez `QUASAR-<version>-win64-setup.exe` depuis [GitHub Releases](https://github.com/qzartec/quasar/releases) pour une installation guidée avec raccourcis Menu Démarrer/Bureau, inscription dans Applications installées (`uninstall.exe` préserve le profil et le coffre-fort), vérification SHA-256 et mises à jour automatiques transparentes (`--silent` pris en charge).
- **Windows x64 (ZIP portable) :** Téléchargez `QUASAR-<version>-win64.zip` depuis [GitHub Releases](https://github.com/qzartec/quasar/releases), extrayez-le et lancez `QUASAR.exe`.
- **Fedora Linux x86_64 ([COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — recommandé, Fedora 43–45, mises à jour automatiques `dnf`) :**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64 (RPM direct) :**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal-6.42.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64 (paquet `.deb`) :**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal_6.42.0_amd64.deb
  sudo apt install ./quasar-terminal_6.42.0_amd64.deb
  ```
- **Linux x86_64 (AppImage universel — Ubuntu, Debian, Mint, Arch, Fedora) :**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/QUASAR-Terminal-6.42.0-x86_64.AppImage
  chmod +x QUASAR-Terminal-6.42.0-x86_64.AppImage
  ./QUASAR-Terminal-6.42.0-x86_64.AppImage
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
