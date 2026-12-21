<div align="center">

<img src="../../assets/codebase-256.png" alt="QUASAR Terminal Logo" width="112" height="112" />

# QUASAR Terminal

**Espacio de trabajo nativo en Rust para SSH/SFTP, RDP, VNC, gestión de archivos, edición de código y diagnóstico de red.**

Gratuito y de código abierto para uso personal y empresarial — sin motor de navegador, sin cuentas, sin muros de pago y sin telemetría.

[English](../../README.md) | [Deutsch](README.de.md) | **Español** | [Français](README.fr.md) | [简体中文](README.zh-CN.md) | [Русский](README.ru.md)

<br />

<img src="../../docs/images/quasar-demo.gif" alt="Demostración de QUASAR Terminal" width="900" />

</div>

---

## Capturas de pantalla

<p align="center">
  <img src="../../docs/images/01-workspace-map.png" alt="Espacio de trabajo y mapa de servidores" width="860" /><br />
  <sub><b>Espacio de trabajo y mapa de servidores</b> — conexiones guardadas con topología interactiva.</sub>
</p>

<table>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/02-ssh-explorer-ai.png" alt="Terminal SSH, Explorador SFTP y Asistente de IA" /><br /><sub><b>Terminal SSH + Explorador SFTP + IA opcional</b></sub></td>
    <td align="center" width="50%"><img src="../../docs/images/03-file-manager.png" alt="Gestor de archivos de doble panel" /><br /><sub><b>Gestor de archivos de doble panel</b></sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/04-code-editor.png" alt="Editor de código con Buscar y Reemplazar" /><br /><sub><b>Editor de código y Buscar/Reemplazar</b></sub></td>
    <td align="center" width="50%"><img src="../../docs/images/05-network-ping.png" alt="Monitor Ping multi-host" /><br /><sub><b>Monitor Ping multi-host y gráficos RTT</b></sub></td>
  </tr>
</table>

---

## ¿Por qué QUASAR Terminal?

- **Rendimiento nativo en Rust:** inicio instantáneo, actualización de interfaz basada en eventos y consumo de CPU/GPU cercano a cero en reposo.
- **Todo en una sola ventana:** SSH/SFTP/SCP, RDP (IronRDP), VNC, FTP/FTPS, SMB/NFS, S3, terminales locales, puertos serie, túneles, macros y herramientas de red.
- **100 % gratuito para particulares y empresas:** licencia Apache-2.0, sesiones ilimitadas, sin dependencia de la nube y sin telemetría.
- **Seguridad por diseño:** bóveda cifrada integrada con el sistema operativo (Windows DPAPI / Credential Manager, Linux Secret Service). El asistente de IA es opcional, está desactivado por defecto y exige consentimiento explícito por sesión SSH.

## Características principales

- **SSH + SSH Explorer:** Terminal de baja latencia y árbol de archivos en una sola sesión SSH, diseños divididos esquemáticos interactivos (6 diseños con pulsación larga o menú contextual, arrastrar y soltar en sectores, fondo verde claro en la pestaña activa, resaltado verde de pestañas divididas y persistencia en pestañas fijadas), encabezado de identidad SSH (grupo, nombre e IP con enmascaramiento en Streamer Mode) en el borde superior derecho del marco, manejo reforzado de `Ctrl+C` y teclas de flecha en SSH (actualización a `bash`, restablecimiento de `DECCKM`, guarda de consola), autenticación SSH nativa con tarjeta inteligente PIV sobre PC/SC (selección de ranura, PIN aislado y confirmación táctil), opción de perfil para priorizar el agente SSH del sistema con respaldo automático, submenús rápidos al mantener pulsado `1 s` o hacer doble toque rápido en `Shift` (Contraseñas, `Shift+1..9`) y `Alt` (Historial de comandos, `Alt+1..9`), indicador de distribución de teclado en el cursor y los campos de contraseña/Vault (verde para inglés, naranja para otros idiomas), botón `+` en cada grupo para crear conexiones rápidamente, prueba real de conexión SSH y guardado opcional en Vault, interruptor global de monitoreo SSH en la barra compacta, Smart Paste Guard, etiquetas `PROD`/`STG`/`LAB`, resaltado de salida con reglas regex, `OSC 8`/`OSC 133`, `ZMODEM` integrado, `ssh-copy-id`, `Run on N Hosts`, registro automático y exportación HTML/TXT, ventanas desacoplables (`Tear-off`), paleta de comandos `Ctrl+K`, SFTP completo sobre OpenSSH (`ssh -s sftp`) y Drag & Drop nativo (Windows, GNOME/Wayland, X11).
- **RDP y VNC (Windows y Linux):** terminal en vivo del registro de conexión RDP (seleccionable y copiable en errores), respaldo de compatibilidad TLS 1.2, prueba real de conexión e indicadores ping en tarjetas RDP, diagnóstico de fallos y reintento sin NLA confirmado, multimonitor, control de portapapeles, redirección de discos y USB, Entra ID, entrada táctil y ratón relativo, audio, tarjetas inteligentes, RD Gateway, importación/exportación `.rdp` y VNC (RFB) con sincronización de portapapeles y pantalla completa.
- **Gestor de archivos de doble panel:** endpoints independientes (Local, SSH/SFTP, FTP/FTPS, SMB, NFS, S3), copia directa servidor a servidor, indicador de progreso en dos capas, búsqueda recursiva y Drag & Drop nativo en Windows, GNOME/Wayland y X11.
- **Editor de código y registro de errores:** resaltado de sintaxis (`syntect`/`two-face`), Buscar y Reemplazar con regex, formateo JSON/XML, guardado remoto multietapa con `sudo`/`doas` y lectura `0600 root`, y tabla de errores ordenable con búsqueda, zoom persistente y copia al seleccionar.
- **Topología de red, Traceroute y servidores locales:** topología 3D nativa unificada en Windows y Linux con protección frente a proxies VPN, nodos coloreados por severidad de puertos (naranja/rojo) con Nombre e IP, mapa Traceroute con línea roja de 5 pt (nativo en Linux), monitor Ping con gráficos RTT y CSV, escáner de puertos, Wake-on-LAN, IPv6 y servidores locales SFTP/HTTP/TFTP/VNC/NFS.
- **Actualizaciones, control de IA, Vault, políticas y 6 idiomas:** instalador nativo `setup.exe` para Windows con barra lateral animada y actualizaciones integradas (instalador/ZIP de Windows, Fedora RPM, `.deb`, AppImage) con ventana de novedades estilo web y registro `UPDATE`; submenú unificado **Configuración → IA** para el asistente SSH opcional (respuestas de hasta 64 KiB, `ui_action` confirmadas con apertura directa de archivos remotos en el editor, reintento seguro, objetivo de tarea editable) y control externo de agentes de IA en cuatro niveles; centro de Confirmaciones y decisiones recordadas, credenciales nombradas en Vault, gestor `known_hosts`, modo de políticas empresariales de solo lectura, importadores de sesiones y `ssh_config`, modos gráficos (`LowPower`/`Software` Direct3D 12 WARP/`HighPerformance`), modo minimalista (`0` repintados en reposo); English, Deutsch, Español, Français, 简体中文, Русский (escalado DPI 75–175 %).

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
- **Windows x64 (Instalador nativo — recomendado):** Descarga y ejecuta `QUASAR-<versión>-win64-setup.exe` desde [GitHub Releases](https://github.com/qzartec/quasar/releases) para una instalación guiada con accesos directos, registro en Aplicaciones instaladas (`uninstall.exe` conserva tu perfil y Vault), verificación SHA-256 y actualizaciones automáticas integradas (admite `--silent`).
- **Windows x64 (ZIP portable):** Descarga `QUASAR-<versión>-win64.zip` desde [GitHub Releases](https://github.com/qzartec/quasar/releases), descomprímelo y ejecuta `QUASAR.exe`.
- **Fedora Linux x86_64 ([COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — recomendado, Fedora 43–45, actualizaciones automáticas `dnf`):**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64 (RPM directo):**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal-6.42.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64 (paquete `.deb`):**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal_6.42.0_amd64.deb
  sudo apt install ./quasar-terminal_6.42.0_amd64.deb
  ```
- **Linux x86_64 (AppImage universal — Ubuntu, Debian, Mint, Arch, Fedora):**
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
