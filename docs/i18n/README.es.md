<div align="center">

<img src="../../assets/codebase-256.png" alt="QUASAR Terminal Logo" width="112" height="112" />

# QUASAR Terminal

**Espacio de trabajo nativo en Rust para SSH/SFTP, RDP, VNC, diseños divididos interactivos, gestión de archivos, Troy Disk Auditor integrado, edición de código, diagnóstico de red 3D y control opcional de agentes IA por MCP.**

Gratuito y de código abierto para uso personal y empresarial — sin motor de navegador, sin cuentas, sin muros de pago y sin telemetría.

[English](../../README.md) | [Deutsch](README.de.md) | **Español** | [Français](README.fr.md) | [简体中文](README.zh-CN.md) | [Русский](README.ru.md)

<br />

<img src="../../docs/images/quasar-demo.gif" alt="Demostración de QUASAR Terminal v6.42" width="900" />

</div>

---

## Capturas de pantalla

<p align="center">
  <img src="../../docs/images/01-workspace-map.png" alt="Espacio de trabajo y mapa animado de servidores" width="860" /><br />
  <sub><b>Espacio de trabajo y mapa de servidores</b> — conexiones guardadas por grupos con creación rápida y topología animada.</sub>
</p>

<table>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/06-split-layouts.png" alt="Diseños divididos esquemáticos interactivos y encabezados SSH" /><br /><sub><b>Diseños divididos interactivos y marcos SSH</b> — 6 esquemas, borde verde de división, reinicio y grupo/nombre/IP.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/02-ssh-explorer-ai.png" alt="Terminal SSH, Explorador SFTP y Asistente de IA opcional" /><br /><sub><b>Terminal SSH + Explorador SFTP + IA opcional</b> — pestaña activa verde claro, sincronización de carpeta y confirmación de comandos.</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/03-file-manager.png" alt="Gestor de archivos de doble panel" /><br /><sub><b>Gestor de archivos de doble panel</b> — Local, SFTP, SCP, FTP/FTPS, SMB, NFS y S3 con Drag &amp; Drop nativo.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/04-code-editor.png" alt="Editor de código con resaltado, Markdown/JSON/Diff y Buscar/Reemplazar" /><br /><sub><b>Editor de código y Regex Buscar/Reemplazar</b> — resaltado sintáctico, vista Markdown, árbol JSON, Diff y guardado con <code>sudo</code>/<code>doas</code>.</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/07-network-topology-3d.png" alt="Topología de red 3D nativa unificada con inspector de host" /><br /><sub><b>Topología de red 3D nativa</b> — grafo 3D multisubred, severidad por puertos abiertos, inspector de host y exportación XLSX.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/05-network-ping.png" alt="Monitor Ping multi-host con gráficos RTT" /><br /><sub><b>Monitor Ping multi-host y gráficos RTT</b> — seguimiento simultáneo de latencia, pérdida de paquetes y exportación CSV.</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/09-troy-disk-auditor.png" alt="Troy Disk Auditor integrado con mapa sunburst y colector" /><br /><sub><b>Troy Disk Auditor integrado</b> — mapa sunburst interactivo para Local, SMB, SSH, SFTP, FTP/FTPS y S3 con filtro de propietarios y copias ZIP64.</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/10-troy-ssh-scanning.png" alt="Troy Disk Auditor — escaneo SSH remoto en vivo" /><br /><sub><b>Troy Disk Auditor — escaneo remoto en vivo</b> — análisis rápido en streaming por SSH/SFTP/FTP/S3 con velocidad en tiempo real y Stop &amp; Show.</sub></td>
  </tr>
</table>

<p align="center">
  <img src="../../docs/images/08-ai-agent-control.png" alt="Control opcional de agentes IA externos por MCP, CLI y AccessKit" width="860" /><br />
  <sub><b>Control de agentes IA externos (Opt-in)</b> — desactivado por defecto, inicio en solo lectura, redacción de secretos y registro de auditoría.</sub>
</p>

---

## ¿Por qué QUASAR Terminal?

- **Rendimiento nativo en Rust:** inicio instantáneo, actualización de interfaz basada en eventos y consumo de CPU/GPU cercano a cero en reposo.
- **Todo en una sola ventana:** SSH/SFTP/SCP, RDP (IronRDP), VNC, FTP/FTPS, SMB/NFS, S3, terminales locales, puertos serie, túneles, fragmentos, macros y herramientas de red.
- **100 % gratuito para particulares y empresas:** licencia Apache-2.0, sesiones ilimitadas, sin dependencia de la nube y sin telemetría.
- **Seguridad por diseño:** bóveda cifrada integrada con el sistema operativo (Windows DPAPI / Credential Manager, Linux Secret Service), políticas empresariales (Windows ADMX/GPO y Linux JSON), Streamer Mode y funciones de IA/agentes totalmente desactivadas por defecto.

## Características principales

- **SSH + SSH Explorer + divisiones + telemetría:** Terminal de baja latencia y árbol de archivos en una sola sesión SSH; reconexión automática unificada con TCP keepalive del sistema y copias `.bak` automáticas de perfiles; ventana independiente **Procesos y telemetría** (gráficos Braille 2×4 de CPU, RAM/SWAP, Disco L/E, Red/Túnel RX/TX, tabla ordenable y confirmación `SIGTERM`/`SIGKILL`); lanzador de **Herramientas** en mosaico y barra de herramientas activas en el panel izquierdo; pestañas divididas agrupadas con marco verde oscuro y cierre en un clic, pestaña activa verde claro e identidad SSH (grupo, nombre, IP); diálogo bidireccional de permisos (octal ↔ casillas ↔ simbólico); tarjeta inteligente PIV sobre PC/SC; enrutamiento adaptativo con omisión de VPN; submenús rápidos `Shift` (Contraseñas) y `Alt` (Historial); Smart Paste Guard; etiquetas `PROD`/`STG`/`LAB`; resaltado regex con editor de reglas; `OSC 8`/`OSC 133`; `ZMODEM`; `ssh-copy-id`; `Run on N Hosts`; registro de sesión y exportación TXT/HTML; reconexión WinRM; ventanas `Tear-off`; paleta `Ctrl+K` y OpenSSH SFTP.
- **Troy Disk Auditor integrado (`v0.12.0`):** Mapa sunburst interactivo con leyenda de 8 categorías para Local, SMB/UNC, SSH, SFTP, FTP/FTPS y S3, escaneo completo de subvolúmenes Btrfs en Linux (local y SSH), reescaneo de subcarpetas (`F5`), indexación diferida de propietarios, copia ZIP64 en streaming sin archivos temporales y operaciones entre protocolos.
- **RDP y VNC (Windows y Linux):** Terminal en vivo del registro de conexión RDP, respaldo TLS 1.2, reconexión automática, pruebas reales y marcadores ping, multimonitor, redirección de discos/USB, Entra ID, entrada táctil y ratón relativo, audio, tarjetas inteligentes, RD Gateway, importación/exportación `.rdp` y VNC (RFB) con renderizado incremental Tight 2K/4K, reconexión no bloqueante y pantalla completa.
- **Gestor de archivos de doble panel:** Endpoints independientes (Local, SSH/SFTP, SCP, FTP/FTPS autorrecuperable con reanudación `REST`/`MDTM`, SMB, NFS, S3 virtualizado con `Range`/`If-Match` y renovación de token STS), columna ordenable «Tipo», tareas agrupadas de Drag & Drop con botón verde «LISTO. Cerrar», copia servidor a servidor, búsqueda recursiva, archivos comprimidos y Drag & Drop nativo en Windows, GNOME/Wayland y X11.
- **Editor de código y registro de errores:** resaltado de sintaxis (`syntect`/`two-face`), **vista previa Markdown**, **árbol JSON**, **vista Diff**, visor de registros grandes, Buscar y Reemplazar con regex, formateo JSON/XML, guardado remoto multietapa con `sudo`/`doas` y lectura `0600 root`, y tabla de errores ordenable con búsqueda, zoom persistente y copia al seleccionar.
- **Topología 3D, Traceroute y servidores locales:** topología 3D nativa unificada en Windows y Linux con protección frente a proxies VPN, nodos coloreados por severidad de puertos (verde/naranja/rojo), etiquetas Nombre + IP, inspector de host y exportación XLSX; mapa Traceroute con línea roja de 5 pt (nativo en Linux); monitor Ping con gráficos RTT y CSV; escáner de puertos; Wake-on-LAN; IPv6 y servidores locales SFTP/HTTP/TFTP/VNC/NFS.
- **Instalador, actualizaciones, control de IA, Vault, políticas y 6 idiomas:** instalador nativo `setup.exe` para Windows con barra lateral animada en tiempo real y actualizaciones integradas (instalador/ZIP de Windows, Fedora RPM, `.deb`, AppImage) con ventana de novedades estilo web y registro `UPDATE`; submenú unificado **Configuración → IA** para el asistente SSH opcional (respuestas de hasta 64 KiB, `ui_action` confirmadas con apertura directa de archivos remotos en el editor, reintento seguro, objetivo de tarea editable) y control externo de agentes de IA en cuatro niveles; centro de Confirmaciones y decisiones recordadas, copias automáticas y credenciales nombradas en Vault, gestor `known_hosts`, políticas empresariales (ADMX/GPO y Linux JSON), importadores de sesiones y `ssh_config`, modos gráficos (`LowPower`/`Software` Direct3D 12 WARP/`HighPerformance`), modo minimalista (`0` repintados en reposo); 6 idiomas y escalado DPI 75–175 %.

## Control de interfaz para agentes de IA (Opt-in)

QUASAR Terminal ofrece control opcional de cuatro niveles para agentes de IA (desactivado por defecto, fail-closed) bajo **Configuración → IA**: servidor MCP por stdio (`quasar-terminal mcp`, 23 herramientas y 4 recursos), CLI (`quasar-terminal ctl`, 14 subcomandos), árboles de accesibilidad nativos vía AccessKit (Windows UIA / Linux AT-SPI2) y capturas Set-of-Mark con secretos redactados:
- [llms.txt](../../llms.txt) — índice compacto legible por máquinas para agentes de IA.
- [AI-AGENT-GUIDE.md](../../AI-AGENT-GUIDE.md) — guía rápida, configuración MCP, orden óptimo de llamadas y recuperación ante errores.
- [docs/AI-AGENT-CONTROL.md](../../docs/AI-AGENT-CONTROL.md) — referencia técnica completa (23 herramientas MCP, 4 recursos, 14 comandos `ctl`, `automation_id`, `ui_action` y políticas).

## Instalación

- **Windows x64 (Scoop):**
  ```powershell
  scoop bucket add qzartec https://github.com/qzartec/scoop-bucket
  scoop install qzartec/quasar-terminal
  ```
- **Windows x64 (`winget` — validaciones y CLA aprobados en [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs/pulls?q=is%3Apr+Qzartec.QuasarTerminal), pendiente de fusión):**
  ```powershell
  winget install Qzartec.QuasarTerminal
  ```
- **Windows x64 (`Chocolatey` — comprobaciones automáticas aprobadas en [community.chocolatey.org](https://community.chocolatey.org/packages/quasar-terminal), pendiente de moderador):**
  ```powershell
  choco install quasar-terminal
  ```
- **Windows x64 (Instalador nativo — recomendado):** Descarga y ejecuta `QUASAR-<versión>-win64-setup.exe` desde [GitHub Releases](https://github.com/qzartec/quasar/releases) para una instalación guiada con barra lateral animada, accesos directos, registro en Aplicaciones instaladas (`uninstall.exe` conserva tu perfil y Vault), verificación SHA-256 y actualizaciones automáticas integradas (admite `--silent`).
- **Windows x64 (ZIP portable):** Descarga `QUASAR-<versión>-win64.zip` desde [GitHub Releases](https://github.com/qzartec/quasar/releases), descomprímelo y ejecuta `QUASAR.exe`.
- **Fedora Linux x86_64 ([COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — recomendado, Fedora 43–45, actualizaciones automáticas `dnf`):**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64 (RPM directo):**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.44.0-1.fc45/quasar-terminal-6.44.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64 (paquete `.deb`):**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.44.0-1.fc45/quasar-terminal_6.44.0_amd64.deb
  sudo apt install ./quasar-terminal_6.44.0_amd64.deb
  ```
- **Linux x86_64 (AppImage universal — Ubuntu, Debian, Mint, Arch, Fedora):**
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
- **Linux (Flatpak / Flathub — manifiesto preparado, pendiente de revisión):** `io.github.qzartec.QuasarTerminal` ([qzartec/flathub](https://github.com/qzartec/flathub/tree/io.github.qzartec.QuasarTerminal)).

Compilar desde el código fuente:

```bash
git clone https://github.com/qzartec/quasar.git
cd quasar
cargo build --release --locked
```

## Licencia y atribución

Licenciado bajo **Apache License 2.0** — consulta [LICENSE](../../LICENSE) y [NOTICE](../../NOTICE).  
Cualquier fork o redistribución debe conservar los avisos de atribución incluidos en [NOTICE](../../NOTICE) conforme a la sección 4(d) de Apache-2.0.

Copyright © 2026 Andrey Filatov, Egor Filatov.
