# QUASAR Terminal — Release Notes

## 6.36.0.1

Reliable locale-independent updates and a redesigned web-style What's New dialog.

### Interface
- **Web-Style What's New Modal**: Rebuilt the update announcement window with a dark emerald gradient hero header, QUASAR emblem, version transition badge, package size and platform chips, color-coded vector category icons, elevated feature cards, and readable typography with styled inline `code` pills across all 6 interface languages and 75–250% DPI scaling.

### Bug Fixes
- **Updater Staging & Handoff Hardening**: Ensured downloaded update archives are flushed before verification and enabled safe overwrite handling for staged incoming files in `app_update.ps1` during transactional replacement.
- Synchronized with Fedora `6.36.0-1.fc45` from the same source tree.

## 6.36.0-1.fc45

Fixes in-app Fedora RPM updates on Russian and non-English locales and introduces a web-style What's New dialog.

### Bug Fixes
- **Locale-Independent Fedora RPM Verification**: Replaced fragile text-matching of localized `rpm -K --nosignature` output (such as localized status and digest labels on Russian, German, Spanish, French, and Chinese systems) with strict exit-code verification plus structured `%{SHA256HEADER}` and package identity `--queryformat` checks (with `LC_ALL=C` retained for uniform diagnostics), while keeping the user's desktop locale intact when relaunching QUASAR.
- **Resilient Fedora Update Script & Rollback**: Added a 30-second timeout for optional `recovery.rpm` backup downloads, extended parent-exit waiting in `app_update.sh` to 30 seconds, flushed downloaded packages before verification, and passed relaunch status variables cleanly via `/usr/bin/env`.

### Interface
- **Web-Style What's New Modal**: Rebuilt the update announcement window with a dark emerald gradient hero header, QUASAR emblem, version transition badge, package size and platform chips, color-coded vector category icons, elevated feature cards, and readable typography with styled inline `code` pills across all 6 interface languages and 75–250% DPI scaling.
- Synchronized with Windows `6.36.0.1` from the same source tree.

## 6.35.0.1

- **SSH Terminal Quick Submenus (`Shift` & `Alt` 0.5-Second Hold)**: Holding `Shift` for 0.5 seconds in a focused SSH terminal opens the **Passwords** quick submenu with enlarged circular `1`–`9` badges for instant `Shift+1`–`Shift+9` insertion (`Up`/`Down` + `Enter` also supported). Holding `Alt` for 0.5 seconds opens the **Command History** quick submenu with top-to-bottom `1`–`9` badges for `Alt+1`–`Alt+9`. Releasing `Shift` or `Alt` immediately dismisses the submenu and returns focus to the terminal, and smart placement keeps a one-row bottom margin by flipping upward from the cursor when needed.
- **Reliable SSH Remote File Editing & Elevation**: Added a multi-stage remote save pipeline supporting SFTP atomic write (`posix-rename@openssh.com` with SFTP v3 fallback), SFTP in-place write for group-writable/ACL/read-only-dir/bind-mount files, direct `uid == 0` shell write, `sudo -n`, one-shot `sudo -k -S` session password reuse, and `doas`/`su -s /bin/sh` with non-blocking channel I/O, sanitized `stderr` reporting, symlink target resolution, CRLF/UTF-8 BOM preservation, `Enter` submission in the privilege dialog, and privileged `0600 root:root` reading.
- **Unified Native 3D Network Topology & Scan Defaults**: Switched Network Topology results on Windows to the same built-in interactive 3D graph, host table, search, node actions (Scan, Ping, Trace), and XLSX export used on Linux, and updated default scan parameters to 50 worker threads and TCP ports 10–500.
- **Manual Update Check, Window State & Appearance Setup**: Added **Check for updates** to the Settings menu and command palette (all 6 languages), fixed main window maximized/fullscreen state restoration on reopen without losing normal geometry, and updated Settings → **Appearance** to open the language and theme setup wizard.
- **Cross-Module Stability, Connection Resilience & Diagnostics**: Fixed Windows Unicode key/`known_hosts` paths in `libssh2`, RDP Windows `WinClipboard` STA threading and channel isolation, VNC VeNCrypt TLS handshake/flush handling and RealVNC/macOS RFB negotiation, built-in browser proxy authentication (`407`), `vt100` terminal resize after fullscreen apps (`vim`/`nano`/`htop`), Connection Error Log IP sorting, Serial UTF-8 device validation, FTP/FTPS keepalive/TLS 1.3 reuse/resume, AWS S3 multipart retry/abort diagnostics, AI Assistant GitHub Copilot Device Flow/Refresh and context limits, and Windows auto-updater rollback retries.
- Synchronized with Fedora `6.35.0-1.fc45` from the same source tree.

## 6.35.0-1.fc45

- **SSH Terminal Quick Submenus (`Shift` & `Alt` 0.5-Second Hold)**: Holding `Shift` for 0.5 seconds in a focused SSH terminal opens the **Passwords** quick submenu with enlarged circular `1`–`9` badges for instant `Shift+1`–`Shift+9` insertion (`Up`/`Down` + `Enter` also supported). Holding `Alt` for 0.5 seconds opens the **Command History** quick submenu with top-to-bottom `1`–`9` badges for `Alt+1`–`Alt+9`. Releasing `Shift` or `Alt` immediately dismisses the submenu and returns focus to the terminal, with smart bottom-margin upward placement near screen edges.
- **Reliable SSH Remote File Editing & Elevation**: Added a multi-stage remote save pipeline supporting SFTP atomic write, in-place fallback for bind-mounts and group-writable/ACL files, direct `uid == 0` write, `sudo -n`, `sudo -k -S` session password reuse, `doas`/`su -s /bin/sh`, non-blocking I/O, sanitized `stderr` diagnostics, CRLF/BOM preservation, and `0600 root:root` reading.
- **Manual Update Check, Window State & Unified 3D Topology**: Added **Check for updates** to the Settings menu and command palette (all 6 languages), hardened maximized/fullscreen startup state preservation under Wayland compositors, updated Settings → **Appearance** to open the language and theme setup wizard, and unified Network Topology defaults (50 worker threads, TCP ports 10–500).
- **Linux/Wayland, Connection Resilience & Diagnostics**: Fixed Linux local directory cross-device move (`rewinddir`), `Xephyr` `PR_SET_PDEATHSIG` lifecycle, Wayland tray hide handling and `pipe2(O_CLOEXEC)` DnD/clipboard races, Linux `glow` modal error reporting, X11 `dlsym` null checks and input/focus handling, Linux `BrowserRuntime` process-group cleanup, `vt100` resize after fullscreen apps, Linux Traceroute hop TTLs, SMB/NFS `gio`/`pkexec` handling, RDP/VNC/FTP/S3/AI Assistant resilience, and Fedora `app_update.sh` duplicate RPM rollback handling.
- Synchronized with Windows `6.35.0.1` from the same source tree.

## 6.34.5.1

- **SSH Terminal Quick Submenus (`Shift` & `Alt` 0.5-Second Hold)**: Reduced the hold activation threshold for `Shift` (**Passwords**) and `Alt` (**Command History**) quick submenus from 1.0 second to 0.5 seconds for faster access.
- Synchronized with Fedora `6.34.5-1.fc45` from the same source tree.

## 6.34.5-1.fc45

- **SSH Terminal Quick Submenus (`Shift` & `Alt` 0.5-Second Hold)**: Reduced the hold activation threshold for `Shift` (**Passwords**) and `Alt` (**Command History**) quick submenus from 1.0 second to 0.5 seconds for faster access.
- Synchronized with Windows `6.34.5.1` from the same source tree.

## 6.34.4.1

- **SSH Terminal Quick Submenus (`Shift` & `Alt` 1-Second Hold Polish)**: Reduced the hold activation threshold for `Shift` (**Passwords**) and `Alt` (**Command History**) quick submenus from 2 seconds to 1 second, enlarged the circular `1`–`9` shortcut badges for readability, automatically dismiss the quick submenu and return focus to the SSH terminal as soon as `Shift` or `Alt` is released, and added bottom-edge placement with a one-row margin that flips the submenu upward from the cursor whenever it does not fit below.
- Synchronized with Fedora `6.34.4-1.fc45` from the same source tree.

## 6.34.4-1.fc45

- **SSH Terminal Quick Submenus (`Shift` & `Alt` 1-Second Hold Polish)**: Reduced the hold activation threshold for `Shift` (**Passwords**) and `Alt` (**Command History**) quick submenus from 2 seconds to 1 second, enlarged the circular `1`–`9` shortcut badges for readability, automatically dismiss the quick submenu and return focus to the SSH terminal as soon as `Shift` or `Alt` is released, and added bottom-edge placement with a one-row margin that flips the submenu upward from the cursor whenever it does not fit below.
- Synchronized with Windows `6.34.4.1` from the same source tree.

## 6.34.3.1

- **SSH Terminal Quick Submenus (`Shift` & `Alt` Long-Hold)**: Holding `Shift` for more than 2 seconds in a focused SSH terminal opens the **Passwords** quick submenu with keyboard focus (`Up`/`Down` navigation, `Enter` to insert the selected password, `Esc` to cancel, and automatic focus return to the SSH terminal). While `Shift` is held, the first 9 passwords display circular `1`–`9` badges at top-left so `Shift+1`–`Shift+9` inserts the corresponding password immediately. Holding `Alt` for more than 2 seconds opens the **Command History** quick submenu with the same keyboard navigation, top-to-bottom circular `1`–`9` badges while `Alt` is held, `Alt+1`–`Alt+9` quick insertion, `Esc` cancel, and focus return.
- **Reliable SSH Remote File Editing & Elevation**: Added a multi-stage remote save pipeline supporting SFTP atomic write (`posix-rename@openssh.com` with SFTP v3 fallback), SFTP in-place write for group-writable/ACL/read-only-dir/bind-mount files, direct `uid == 0` shell write, `sudo -n`, one-shot `sudo -k -S` session password reuse, and `doas`/`su -s /bin/sh` with non-blocking channel I/O, sanitized `stderr` reporting, symlink target resolution, CRLF/UTF-8 BOM preservation, `Enter` submission in the privilege dialog, and privileged `0600 root:root` reading.
- **Cross-Module Stability, Connection Resilience & Error Diagnostics**: Fixed Windows Unicode key/`known_hosts` paths in `libssh2`, RDP Windows `WinClipboard` STA threading and channel isolation, VNC VeNCrypt TLS handshake/flush handling and RealVNC/macOS RFB negotiation, built-in browser proxy authentication (`407`), `vt100` terminal resize after fullscreen apps (`vim`/`nano`/`htop`), Connection Error Log IP sorting, Serial UTF-8 device validation, FTP/FTPS keepalive/TLS 1.3 reuse/resume, AWS S3 multipart retry/abort diagnostics, AI Assistant GitHub Copilot Device Flow/Refresh/context byte limits/security checks, Network Topology/Map/Ping Monitor diagnostics, and Windows auto-updater rollback retries.
- Synchronized with Fedora `6.34.3-1.fc45` from the same source tree.

## 6.34.3-1.fc45

- **SSH Terminal Quick Submenus (`Shift` & `Alt` Long-Hold)**: Holding `Shift` for more than 2 seconds in a focused SSH terminal opens the **Passwords** quick submenu with keyboard focus (`Up`/`Down`, `Enter`, `Esc`, and focus return) plus top-left circular `1`–`9` badges while `Shift` is held for instant `Shift+1`–`Shift+9` insertion. Holding `Alt` for more than 2 seconds opens the **Command History** quick submenu with the same keyboard navigation, top-to-bottom circular `1`–`9` badges while `Alt` is held, `Alt+1`–`Alt+9` quick insertion, `Esc` cancel, and focus return.
- **Reliable SSH Remote File Editing & Elevation**: Added a multi-stage remote save pipeline supporting SFTP atomic write, in-place fallback for bind-mounts and group-writable/ACL files, direct `uid == 0` write, `sudo -n`, `sudo -k -S` session password reuse, `doas`/`su -s /bin/sh`, non-blocking I/O, sanitized `stderr` diagnostics, CRLF/BOM preservation, and `0600 root:root` reading.
- **Linux/Wayland, Connection Resilience & Diagnostics**: Fixed Linux local directory cross-device move (`rewinddir`), `Xephyr` `PR_SET_PDEATHSIG` lifecycle, Wayland tray hide handling and `pipe2(O_CLOEXEC)` DnD/clipboard races, Linux `glow` modal error reporting, X11 `dlsym` null checks and button/wheel/focus handling, Linux `BrowserRuntime` process-group cleanup, `vt100` resize after fullscreen apps, Linux Traceroute hop TTLs, SMB/NFS `gio`/`pkexec` handling, RDP/VNC/FTP/S3/AI Assistant resilience, and Fedora `app_update.sh` duplicate RPM rollback handling.
- Synchronized with Windows `6.34.3.1` from the same source tree.

## 6.34.2.1

- **Manual Update Check in Settings Menu**: Added **Check for updates** to the Settings menu and command palette (localized in all 6 languages). If a newer release is available, it opens the same release-notes and installation modal shown when clicking the update banner; otherwise, it displays a confirmation that the latest version is already installed.
- **Network Topology Scan Defaults**: Updated default Network Topology scan parameters to 50 worker threads and TCP port range 10–500.
- Synchronized with Fedora `6.34.2-1.fc45` from the same source tree.

## 6.34.2-1.fc45

- **Manual Update Check in Settings Menu**: Added **Check for updates** to the Settings menu and command palette (localized in all 6 languages). If a newer release is available, it opens the same release-notes and installation modal shown when clicking the update banner; otherwise, it displays a confirmation that the latest version is already installed.
- **Network Topology Scan Defaults**: Updated default Network Topology scan parameters to 50 worker threads and TCP port range 10–500.
- Synchronized with Windows `6.34.2.1` from the same source tree.

## 6.34.1.1

- **Main Window Maximized State Persistence**: Fixed window size and maximized state restoration on reopen. Previously, closing QUASAR while maximized reopened the window at its prior normal or mouse-resized dimensions because post-creation size and position application cleared the maximized flag. Maximized and fullscreen startup states are now preserved while keeping the saved normal geometry for unmaximizing.
- **Native 3D Network Topology on Windows**: Switched Network Topology results on Windows to the same built-in interactive 3D graph, table, search, host actions (Scan, Ping, Trace), and XLSX export view used on Linux, replacing the embedded WebView2 topology page.
- **Appearance Menu Setup Wizard**: Updated the **Appearance** settings menu item and command palette entry to open the same language and theme setup wizard shown when launching QUASAR with `-setup`.
- Synchronized with Fedora `6.34.1-1.fc45` from the same source tree.

## 6.34.1-1.fc45

- **Main Window Maximized State Persistence**: Hardened maximized and fullscreen startup state preservation so reopening QUASAR after closing while maximized consistently restores the maximized window without overwriting the saved mode during initial compositor configure frames.
- **Unified Native 3D Network Topology**: Unified the Network Topology results window across Linux and Windows on the built-in interactive 3D topology view.
- **Appearance Menu Setup Wizard**: Updated the **Appearance** settings menu item and command palette entry to open the same language and theme setup wizard shown when launching QUASAR with `-setup`.
- Synchronized with Windows `6.34.1.1` from the same source tree.

## 6.34.0.1

- **Adaptive SSH Connection Routing & VPN Fallback**: Added automatic multi-method SSH connection probing when direct routing fails under an active VPN/TUN adapter — trying direct routing, physical-NIC VPN bypass (`IP_UNICAST_IF` + physical IPv4 source + direct uplink DNS for FakeIP), OS system proxy (HTTP CONNECT / SOCKS5), IPv4-only routing, VPN/MTU compatibility handshake, and system OpenSSH. Once authenticated, QUASAR remembers the working method in the server card (**Connection method**) and tries it first on future launches.
- **Automatic SSH Keepalive Heartbeat**: Enabled automatic 20-second SSH keepalive packets across all open SSH connections (built-in terminal workspace, standalone SFTP/SCP, SSH Explorer, jump hosts, SSH proxy gateways, and OpenSSH) plus OS-level TCP `SO_KEEPALIVE` so idle servers and NAT firewalls do not drop open sessions.
- **SSH Workspace & Passwords Submenu**: Added automatic terminal focus on SSH connect, a right-click **Passwords** submenu for per-connection encrypted vault passwords (create, edit, delete, and instant insert with a fading cursor bubble), and Saved Connections panel collapse persistence when closed collapsed with pinned connection tabs.
- **SSH Explorer & File Manager Drag-and-Drop and Error Feedback**: Improved drag-and-drop reliability between OS file managers and QUASAR's SSH Explorer and File Manager panels with full-row directory drop targets, live hover highlights, strict viewport isolation on overlapping windows, symlink-safe file resolution, active outgoing drag polling, and clear dismissible inline error banners and notifications.
- **Redesigned Connection Error Logs**: Rebuilt Error Logs with a full-width search bar and 5-column sortable table (**Protocol**, **Name**, **IP**, European **Date** `DD.MM.YYYY`, **Time** `HH:MM:SS`), paired with a framed details pane displaying active row metadata on the top-left border, persisted zoom (`Ctrl+Wheel`, `Ctrl++`/`-`/`0`), and automatic select-to-copy with a fading cursor confirmation bubble.
- **Network Topology & Map Traceroute Upgrades**: Added transparent-proxy / VPN catch-all detection, multi-layer local discovery (ARP, ICMP, popular TCP ports, mDNS, SSDP, Reverse DNS/NetBIOS), a Reset button, severity-colored topology nodes (orange for open ports, red for critical/high-exposure open ports, green when none) with two-line Name + IP labels, dark-gray CIDR placeholder with bright-white input text, and 5-point red map traceroute lines.
- **SSH AI Assistant & In-App Updater Polish**: Removed the 120-second timeout for long-running shell commands and added prominent **Send** and **Stop** controls; doubled the width and height of the in-app update release-notes modal (`1080×600` max scroll area), aggregated intermediate release notes automatically when upgrading across 2 or more versions, added retry handling for transient Windows file locks during replacement, and added detailed UTF-8 error diagnostics when an update cannot be installed.
- Synchronized with Fedora `6.34.0-1.fc45` from the same source tree.

## 6.34.0-1.fc45

- **Full Windows/Linux Parity & Native Linux Topology/Map**: Added built-in native egui 3D Network Topology and OpenStreetMap Traceroute views inside Linux windows, Linux system tray (`--tray-helper`), full Linux RDP parity (USB redirection, Entra ID / AAD, multi-folder RDPDR, Touch Input, Relative Mouse, multi-monitor), Linux SMB/NFS/WinRM clients, TPM/PIV hardware vault support, and Linux X11/Wayland desktop macro recording.
- **GNOME / Wayland & X11 Drag-and-Drop Fixes**: Fixed bidirectional Drag & Drop between GNOME Files / Nautilus and QUASAR's SSH Explorer and File Manager — draining the Wayland socket before `start_drag` so Mutter accepts pointer serials, using POSIX `pipe()` for `wl_data_offer.receive`, supporting `text/uri-list` and `x-special/gnome-copied-files`, emitting live `HoveredFile` highlights, retaining staged remote files on X11, fixing XWayland detection, and showing clear inline error banners and localized notifications.
- **Adaptive SSH Connection Routing & Automatic 20s Keepalive**: Added automatic multi-method SSH probing under active VPN/TUN adapters (`SO_BINDTODEVICE` physical-NIC bypass + direct uplink DNS, GNOME/env system proxy, IPv4-only, VPN/MTU compat, OpenSSH) with per-server route memory, plus automatic 20-second SSH keepalives and TCP `SO_KEEPALIVE`.
- **SSH Workspace, Passwords Submenu & Error Logs**: Added SSH terminal auto-focus, per-connection right-click **Passwords** submenu with fading cursor bubble, Saved Connections collapse persistence with pinned tabs, and the redesigned 5-column sortable Connection Error Log table with framed zoomable select-to-copy details.
- **Network Topology & Map Traceroute Upgrades**: Added transparent-proxy / VPN catch-all detection, multi-layer local discovery, Reset button, severity-colored topology nodes (orange/red/green) with two-line Name + IP labels, dark-gray CIDR placeholder with bright-white input text, and 5-point red map traceroute lines.
- **In-App Updater Reliability & Diagnostics**: Made recovery RPM backup best-effort (with timeout) on Fedora so upgrading from local, COPR, or older builds no longer fails after download, passed `--setopt=localpkg_gpgcheck=0` to `dnf5` for SHA-256-verified local RPMs, waited for parent exit and ignored harmless `rpm -V` mtime/SELinux context diffs, doubled the release-notes modal size, aggregated intermediate release notes when upgrading across 2 or more versions, and captured full failure diagnostics (`dnf5` / `pkexec` / `rpm -V` output) in the update error dialog.
- Synchronized with Windows `6.34.0.1` from the same source tree.

## 6.33.6.2

- **SSH Explorer & File Manager Drag-and-Drop and Error Feedback**: Improved drag-and-drop reliability between OS file managers and QUASAR's SSH Explorer and File Manager panels across Windows, GNOME/Wayland, and X11. Fixed drop-zone coverage across full directory rows, live drop-target highlights for external and cross-pane drags, strict viewport isolation when windows overlap, symlink-safe external file resolution, and outgoing drag polling under idle repaint throttling. Ensured transfer and drag-and-drop errors always appear visibly in connected SSH Explorer and File Manager via dismissible inline error banners and localized notifications (including unsupported virtual drops and disconnected remote panels).
- **Error Logs Redesign**: Rebuilt the Connection Error Log window with a full-width search field on top and a 5-column sortable table (**Protocol**, **Name**, **IP**, European **Date** `DD.MM.YYYY`, **Time** `HH:MM:SS`) supporting click-to-sort headers. Replaced the right pane with a framed detail box showing the active row's protocol, name, IP, date, and time on the top-left border, zoomable details (`Ctrl+Wheel`, `Ctrl++`/`-`/`0`) with persisted zoom, and automatic select-to-copy to clipboard with a fading confirmation bubble near the mouse pointer.
- **Saved Connections Collapse Persistence**: When the Saved Connections sidebar panel is closed while collapsed and at least one pinned connection tab exists, QUASAR now reopens with the Saved Connections panel collapsed; without pinned connections, the panel reopens expanded as before.
- **Map Traceroute & Network Topology UI Polish**: Styled map traceroute route lines to be consistently red (`#e53935`) with 5-point line width, colored network topology host nodes orange (`#ff9800`) for open ports and red (`#e53935`) for critical/high-exposure open ports (green when none), labeled topology host nodes with both hostname and IP address underneath, and styled the Network Topology IPv4 range (`CIDR`) field with a subtle dark-gray placeholder hint and bright-white typed input text.
- Synchronized with Fedora `6.33.6-1.fc45` from the same source tree.

## 6.33.6-1.fc45

- **SSH Explorer & File Manager Drag-and-Drop and Error Feedback**: Fixed GNOME/Wayland and X11 drag-and-drop between Nautilus / OS file managers and QUASAR's SSH Explorer and File Manager panels — draining the Wayland socket before starting outgoing drags so Mutter accepts pointer serials, using POSIX `pipe()` for `wl_data_offer.receive`, supporting `text/uri-list` and `x-special/gnome-copied-files`, emitting live `HoveredFile` highlights, retaining staged remote files during asynchronous X11 transfers, and fixing XWayland backend detection. Added dismissible error banners and localized notifications for transfer, virtual-URI, and disconnected-panel drops.
- **Error Logs Redesign**: Rebuilt the Connection Error Log window with a full-width search field on top and a 5-column sortable table (**Protocol**, **Name**, **IP**, European **Date** `DD.MM.YYYY`, **Time** `HH:MM:SS`) supporting click-to-sort headers. Replaced the right pane with a framed detail box showing the active row's protocol, name, IP, date, and time on the top-left border, zoomable details (`Ctrl+Wheel`, `Ctrl++`/`-`/`0`) with persisted zoom, and automatic select-to-copy to clipboard with a fading confirmation bubble near the mouse pointer.
- **Saved Connections Collapse Persistence**: When the Saved Connections sidebar panel is closed while collapsed and at least one pinned connection tab exists, QUASAR now reopens with the Saved Connections panel collapsed; without pinned connections, the panel reopens expanded as before.
- **Map Traceroute & Network Topology UI Polish**: Styled native map traceroute lines (both contiguous and dashed segments) to be consistently red (`#e53935`) with 5-point line width, colored native topology host nodes orange (`#ff9800`) for open ports and red (`#e53935`) for critical/high-exposure open ports (green when none), labeled topology host nodes with both hostname and IP address underneath, and styled the Network Topology IPv4 range (`CIDR`) field with a subtle dark-gray placeholder hint and bright-white typed input text.
- Synchronized with Windows `6.33.6.2` from the same source tree.

## 6.33.5.1

- **Adaptive SSH Connection Routing & VPN Fallback**: Added automatic multi-method SSH connection probing when direct routing fails under an active VPN/TUN adapter. QUASAR automatically tries standard direct routing, VPN bypass bound directly to the physical network adapter (`IP_UNICAST_IF` + physical IPv4 source + direct uplink DNS to bypass FakeIP/TUN interception), OS-configured system proxy (HTTP CONNECT / SOCKS5 from WinINET / environment variables), IPv4-only routing, VPN/MTU compatibility handshake mode, and system OpenSSH (`OpenSSH` and `OpenSSH` bound to the physical adapter).
- **Per-Server Connection Method Memory**: Once an SSH server connects and authenticates, QUASAR automatically saves the working connection method in the server's card (**Connection method** field, localized in all 6 languages) without altering Vault credential keys. On subsequent launches, QUASAR immediately tries the saved method first and automatically falls back through the remaining methods (updating the card) if network or VPN conditions change.
- Synchronized with Fedora `6.33.5-1.fc45` from the same source tree.

## 6.33.5-1.fc45

- **Adaptive SSH Connection Routing & VPN Fallback**: Added automatic multi-method SSH connection probing when direct routing fails under an active VPN/TUN adapter. QUASAR automatically tries standard direct routing, VPN bypass bound directly to the physical network adapter (`SO_BINDTODEVICE` + physical IPv4 source + direct uplink DNS to bypass FakeIP/TUN interception), OS-configured system proxy (HTTP CONNECT / SOCKS5 from GNOME proxy settings / environment variables), IPv4-only routing, VPN/MTU compatibility handshake mode, and system OpenSSH (`OpenSSH` and `OpenSSH` bound to the physical adapter).
- **Per-Server Connection Method Memory**: Once an SSH server connects and authenticates, QUASAR automatically saves the working connection method in the server's card (**Connection method** field, localized in all 6 languages) without altering Vault credential keys. On subsequent launches, QUASAR immediately tries the saved method first and automatically falls back through the remaining methods (updating the card) if network or VPN conditions change.
- Synchronized with Windows `6.33.5.1` from the same source tree.

## 6.33.4.1

- **Automatic SSH Heartbeat (Keepalive)**: Enabled automatic periodic SSH keepalive packets every 20 seconds by default (`keepalive_seconds = 0`) across all open SSH connections — built-in SSH terminal workspaces, standalone SFTP/SCP file panels, separate SSH Explorer sessions, jump hosts, SSH gateways/proxies, and OpenSSH terminal sessions (`ServerAliveInterval=20`, `ServerAliveCountMax=3`, `TCPKeepAlive=yes`) — so idle servers, NAT routers, and firewalls no longer drop open connections while respecting any custom non-zero profile interval.
- **Built-in SSH Transport Reliability**: Switched built-in `libssh2` keepalives to `want_reply = false` (preventing unbounded `SSH_MSG_REQUEST_FAILURE` packet queue accumulation during multi-day sessions), propagated profile keepalive intervals to jump hosts and SSH proxy gateways, enabled OS-level TCP `SO_KEEPALIVE` (`SIO_KEEPALIVE_VALS` on Windows) on built-in SSH sockets, and updated the Keepalive field tooltip across all 6 interface languages.
- Synchronized with Fedora `6.33.4-1.fc45` from the same source tree.

## 6.33.4-1.fc45

- **Automatic SSH Heartbeat (Keepalive)**: Enabled automatic periodic SSH keepalive packets every 20 seconds by default (`keepalive_seconds = 0`) across all open SSH connections — built-in SSH terminal workspaces, standalone SFTP/SCP file panels, separate SSH Explorer sessions, jump hosts, SSH gateways/proxies, and OpenSSH terminal sessions (`ServerAliveInterval=20`, `ServerAliveCountMax=3`, `TCPKeepAlive=yes`) — so idle servers, NAT routers, and firewalls no longer drop open connections while respecting any custom non-zero profile interval.
- **Built-in SSH Transport Reliability**: Switched built-in `libssh2` keepalives to `want_reply = false` (preventing unbounded `SSH_MSG_REQUEST_FAILURE` packet queue accumulation during multi-day sessions), propagated profile keepalive intervals to jump hosts and SSH proxy gateways, enabled OS-level TCP `SO_KEEPALIVE` (`TCP_KEEPIDLE`/`TCP_KEEPINTVL`/`TCP_KEEPCNT` on Linux) on built-in SSH sockets, and updated the Keepalive field tooltip across all 6 interface languages.
- Synchronized with Windows `6.33.4.1` from the same source tree.

## 6.33.3.1

- **Network Topology & Port Scanner**: Added transparent proxy / VPN / TUN catch-all detection using unassigned canary ports and in-scan flood guards so synthetic responses no longer populate entire IP ranges or report every TCP port as open; on manual CIDR / L3 tunnel scans, interception aborts cleanly with a clear localized notice, while real MAC-verified LAN devices are preserved with fake open ports hidden and a warning banner.
- **Network Discovery Improvements**: Added multi-layer local discovery without extra dependencies: parallel popular-port TCP probing (`21, 22, 80, 443, 445, 3389, 8080, 8443`) and anti-spoofed TCP RST detection when ICMP ping is blocked, local mDNS (UDP 5353) and SSDP/UPnP (UDP 1900) multicast discovery, timeout-bounded Reverse DNS (PTR) alongside NetBIOS for Stage 3 hostnames, generalized Proxy-ARP flood filtering, Windows ARP neighbor-state validation (`ResolveIpNetEntry2`), smart interface auto-selection skipping VPN/TUN/virtual/APIPA/disconnected adapters, and sequential Stage 2 → Stage 3 progress reporting.
- **SSH Passwords Submenu**: Editing an existing saved password via the SSH terminal right-click **Passwords** submenu now immediately inserts the updated password into the active SSH terminal and displays the fading insertion confirmation near the cursor, matching direct selection.
- Synchronized with Fedora `6.33.3-1.fc45` from the same source tree.

## 6.33.3-1.fc45

- **Network Topology & Port Scanner**: Added transparent proxy / VPN / TUN catch-all detection using unassigned canary ports and in-scan flood guards so synthetic responses no longer populate entire IP ranges or report every TCP port as open; on manual CIDR / L3 tunnel scans, interception aborts cleanly with a clear localized notice, while real MAC-verified LAN devices are preserved with fake open ports hidden and a warning banner.
- **Network Discovery Improvements**: Added multi-layer local discovery without extra dependencies: parallel popular-port TCP probing (`21, 22, 80, 443, 445, 3389, 8080, 8443`) and anti-spoofed TCP RST detection when ICMP ping is blocked, local mDNS (UDP 5353) and SSDP/UPnP (UDP 1900) multicast discovery, timeout-bounded Reverse DNS (PTR) alongside NetBIOS for Stage 3 hostnames, generalized Proxy-ARP flood filtering, stricter Linux `ip neigh` / `ping` responder verification and `NO-CARRIER` / `POINTOPOINT` / `NOARP` interface filtering, smart interface auto-selection skipping VPN/TUN/virtual/APIPA adapters, native topology/map view state reset, and sequential Stage 2 → Stage 3 progress reporting.
- **SSH Passwords Submenu**: Editing an existing saved password via the SSH terminal right-click **Passwords** submenu now immediately inserts the updated password into the active SSH terminal and displays the fading insertion confirmation near the cursor, matching direct selection.
- Synchronized with Windows `6.33.3.1` from the same source tree.

## 6.33.2.1

- Fixed SSH terminal right-click **Passwords** submenu layout and interaction across all screen corners: locked compact submenu width (`248 px`), switched to top-left positioning with `UiKind::Menu` + `Sense::hover()` so clicks on saved passwords, **Create**, **Edit**, and **Delete** always execute reliably, eliminated overlap with the parent menu, and preserved the submenu during diagonal mouse movement to upward-opened lists.
- Synchronized with Fedora `6.33.2-1.fc45` from the same source tree.

## 6.33.2-1.fc45

- Fixed SSH terminal right-click **Passwords** submenu layout and interaction across all screen corners: locked compact submenu width (`248 px`), switched to top-left positioning with `UiKind::Menu` + `Sense::hover()` so clicks on saved passwords, **Create**, **Edit**, and **Delete** always execute reliably, eliminated overlap with the parent menu, and preserved the submenu during diagonal mouse movement to upward-opened lists.
- Synchronized with Windows `6.33.2.1` from the same source tree.

## 6.33.1.1

- Fixed SSH terminal right-click **Passwords** submenu clicks so selecting a saved password, creating a new password, editing an existing password, and deleting a password all execute reliably without the parent menu closing prematurely on mouse-down.
- Synchronized with Fedora `6.33.1-1.fc45` from the same source tree.

## 6.33.1-1.fc45

- Fixed SSH terminal right-click **Passwords** submenu clicks so selecting a saved password, creating a new password, editing an existing password, and deleting a password all execute reliably without the parent menu closing prematurely on mouse-down.
- Synchronized with Windows `6.33.1.1` from the same source tree.

## 6.33.0.1

- Improved the SSH terminal right-click **Passwords** submenu: left-aligned password names, automatic upward placement anchored to the **Passwords** row when opened near the bottom edge of the screen, and an inline **Edit password** icon on every row that opens the password modal with the name pre-filled and focus on the empty password field to overwrite the stored secret.
- Improved the AI Assistant for long-running SSH commands (such as system updates): removed the 120-second command timeout so active commands remain highlighted until the shell prompt returns, replaced the send arrow with a bright **Send** button with white text, and added a **Stop** button right after it to immediately halt all AI requests and terminal command execution.
- Added native in-window rendering for **Network Topology** (interactive 3D graph, table view, search, node inspector, and XLSX export) and **Traceroute on Map** (interactive cached OpenStreetMap tiles and route markers) on Linux so maps open directly inside the application windows.
- Synchronized with Fedora `6.33.0-1.fc45` from the same source tree.

## 6.33.0-1.fc45

- Replaced the separate map window on Linux with native in-window rendering for **Network Topology** (interactive 3D graph, table view, search, node inspector with Scan/Ping/Trace actions, and XLSX export) and **Traceroute on Map** (cached OpenStreetMap tiles, pan/zoom, dashed/solid route segments, and hop markers directly inside the window).
- Improved the SSH terminal right-click **Passwords** submenu: left-aligned password names, automatic upward placement anchored to the **Passwords** row when opened near the bottom edge of the screen, and an inline **Edit password** icon on every row to overwrite the stored password in the encrypted Vault.
- Improved the AI Assistant for long-running SSH commands: removed the 120-second command timeout so active commands remain highlighted until the shell prompt returns, added a bright **Send** button with white text, and added a **Stop** button right after it to immediately halt all AI interaction and terminal sending.
- Synchronized with Windows `6.33.0.1` from the same source tree.

## 6.32.0.1

- Completed a full Windows/Linux cross-platform parity pass across all user subsystems from a single source tree.
- Improved local archive creation (`compress_local`) to resolve the system `tar` binary consistently, and synchronized RDP USB/Entra/touch/relative-mouse/multi-folder capabilities with Linux.
- Synchronized with Fedora `6.32.0-1.fc45` from the same source tree.

## 6.32.0-1.fc45

- **Network & Topology**: Implemented Linux LAN MAC resolution (`link_address`) via `/proc/net/arp`, `ip -4 neigh show`, and unprivileged UDP ARP probing so automatic Network Topology discovery finds all LAN hosts; added distinct `Host Unreachable` (`11003`) and `Net Unreachable` (`11002`) ICMP status parsing; fixed map window reopen error propagation.
- **Desktop Shell, Tray & Windowing**: Added frameless main window edge/corner resizing (`ViewportCommand::BeginResize`), native Linux system tray via an isolated GTK/AppIndicator helper (`--tray-helper`), X11 saved window position restoration (`_NET_WORKAREA` / `restore_linux_x11` / browser `outer_position`), standard Linux FHS search paths for **Third-Party Notices**, and `zenity`/`kdialog` fatal startup error fallback.
- **RDP Parity**: Enabled USB redirection (MS-RDPEUSB via `nusb`/`usbfs`), Entra ID / AAD authentication, multi-folder and read-only RDPDR shared folders (`STATUS_MEDIA_WRITE_PROTECTED`), Touch input (MS-RDPEI via `egui::Event::Touch`), Relative Mouse capture (`CursorGrab::Locked`), system timezone forwarding, physical multi-monitor enumeration (`xrandr --query`), X11 Caps/Num/Scroll Lock sync (`XkbGetIndicatorState`), and RDP trace auto-open.
- **Credentials, Vault & Automation**: Enabled persistent encrypted AI credentials (v2 and legacy) on Linux via Secret Service (`keyring`) + `ChaCha20Poly1305` with purpose-bound AAD; added Linux TPM (`tpm2_rsaencrypt`/`tpm2_rsadecrypt`) and PIV/SmartCard (`pkcs11-tool`) hardware vault factor support; scoped `system_store` `secret-tool` entries per profile; added X11 desktop macro recording and input injection (`libX11`/`libXtst` + Wayland `wtype` fallback).
- **Connections, Shares, Drag & Drop & Servers**: Added Linux SMB (`gio mount` / `cifs`) and NFS (`mount -t nfs`) client mounting with lease cleanup, Unix domain socket connections in **Ports**, Linux **WinRM** client launcher (`pwsh`/`evil-winrm`/`winrs`), X11 outgoing XDND v5 drag-and-drop, Wayland screen capture/input backend (`grim`/`spectacle`/`gnome-screenshot` + `ydotool`) for the built-in VNC server, Unix process-group cleanup (`terminal_io`, `x11_nested`, `ai_cli_process`, `browser_runtime`), `pw-play`/`paplay` terminal bell fallback, and `sshd` PATH discovery.
- Synchronized with Windows `6.32.0.1` from the same source tree.

## 6.31.0.1

- Added a **Reset** button on the Network Topology form to clear previous scan results, progress stages, status, and errors while keeping discovered network interfaces and options intact.
- Enabled **Traceroute on Map** and **Network Topology** on Linux via a native WebKitGTK map window (`--network-webview`), Linux IPv4 subnet/gateway discovery (`ip addr` / `ip route`), and Linux ARP/neighbor MAC table parsing (`/proc/net/arp` and `ip neigh`).
- Synchronized with Fedora `6.31.0-1.fc45` from the same source tree.

## 6.31.0-1.fc45

- Fixed **Traceroute on Map** on Linux by opening the interactive OpenStreetMap route view in a dedicated native WebKitGTK window (`--network-webview`) with loopback URL restriction, tile caching, and automatic lifecycle cleanup, plus improved Linux `ping` stderr/RTT hop parsing.
- Fixed **Network Topology** on Linux by implementing IPv4 subnet and default gateway discovery (`ip -4 -o addr show` and `ip -4 route show default`), ARP/neighbor MAC discovery (`/proc/net/arp` and `ip -4 neigh show`), and the interactive WebKitGTK topology results view.
- Added a **Reset** button on the Network Topology form to clear previous scan results, progress stages, status, and errors while preserving discovered interfaces.
- Synchronized with Windows `6.31.0.1` from the same source tree.

## 6.30.0.1

- Automatically focus the SSH terminal canvas as soon as the SSH connection authenticates and displays output (keeping focus pending until the connect screen finishes and any modal closes).
- Added a **Passwords** submenu to the SSH terminal right-click menu (after Cut, Copy, Paste, and a separator) with **Create**, a separator, and an alphabetically sorted per-connection list of saved passwords stored in the encrypted Vault (with a visible vertical scrollbar when more than 15 entries are present).
- Clicking a saved password name immediately pastes it into the active SSH terminal, closes the menu, and displays a smooth-fading **Password pasted** cursor bubble; each entry also includes a right-side delete icon with a confirmation modal.
- Added the **Create password** modal dialog with **Hint** and masked **Password** fields (Enter submits OK by default) that saves the password to the encrypted Vault for the current SSH connection and immediately pastes it into the terminal with the fading cursor bubble.
- Synchronized with Fedora `6.30.0-1.fc45` from the same source tree.

## 6.30.0-1.fc45

- Automatically focus the SSH terminal canvas as soon as the SSH connection authenticates and displays output (keeping focus pending until the connect screen finishes and any modal closes).
- Added a **Passwords** submenu to the SSH terminal right-click menu (after Cut, Copy, Paste, and a separator) with **Create**, a separator, and an alphabetically sorted per-connection list of saved passwords stored in the encrypted Vault (with a visible vertical scrollbar when more than 15 entries are present).
- Clicking a saved password name immediately pastes it into the active SSH terminal, closes the menu, and displays a smooth-fading **Password pasted** cursor bubble; each entry also includes a right-side delete icon with a confirmation modal.
- Added the **Create password** modal dialog with **Hint** and masked **Password** fields (Enter submits OK by default) that saves the password to the encrypted Vault for the current SSH connection and immediately pastes it into the terminal with the fading cursor bubble.
- Synchronized with Windows `6.30.0.1` from the same source tree.

## 6.29.0.1

- Redesigned the in-app update experience: the bottom-right notification banner now announces a new version without percentages and opens a modal window displaying the formatted release notes when clicked.
- Added three actions to the update modal across all 6 languages: **Skip** (permanently hides only this version while still offering future versions), **Remind later** (snoozes the banner until the next day), and **Update now** (starts the download with the progress bar and installs on exit as before).
- Migrated official releases, source code, and automatic update checks to `https://github.com/qzartec/quasar` with improved GitHub API pagination, redirect handling, and foreground banner visibility.
- Synchronized with Fedora `6.29.0-1.fc45` from the same source tree.

## 6.29.0-1.fc45

- Redesigned the in-app update experience: the bottom-right notification banner now announces a new version without percentages and opens a modal window displaying the formatted release notes when clicked.
- Added three actions to the update modal across all 6 languages: **Skip** (permanently hides only this version while still offering future versions), **Remind later** (snoozes the banner until the next day), and **Update now** (starts the download with the progress bar and installs on exit as before).
- Migrated official releases, source code, and automatic update checks to `https://github.com/qzartec/quasar`, improved GitHub API pagination/redirect handling and foreground banner visibility, and fixed Fedora local RPM digest verification with SHA-256 checks.
- Synchronized with Windows `6.29.0.1` from the same source tree.

## 6.28.0.1

### Terminal & SSH
- Added a dedicated, always-visible vertical scrollbar to the 50-command SSH history popup so long command lists remain accessible without overlapping copy buttons.
- Fixed a terminal crash when rendering emoji variation selectors (`U+FE0F`) at the bottom-right cell of the screen.
- Hardened bracketed paste to strip escape and C1 breakout sequences, preserved SSH auto-reconnect across channel disconnects after `reboot`, added per-session authentication nonces and coalesced background persistence for SSH command history, fixed `DECOM` cursor reporting and empty IME preedit focus recovery, and fixed selection bounds for long soft-wrapped search matches.
- Strengthened SSH host-key verification against algorithm downgrades and improved IPv6/uppercase OpenSSH `known_hosts` matching.
- Fixed shared non-blocking SSH session `EAGAIN` handling during SCP EOF, queued terminal resize delivery, SFTP deep directory traversal handle exhaustion, `su` password prompt detection, remote copy symlink/self-recursion protection, IPv6 proxy formatting, and local proxy bridge authentication.

### File Manager, Editor & Remote Storage
- Fixed local file and folder Move (`F6`) on Linux with full byte-verified bottom-up removal, improved Windows NTFS junction/directory symlink deletion, preserved Unix file permissions on local copy, added native `.zip` extraction with traversal/symlink protection, and shared clipboard state across Commander panes.
- Improved Windows OLE Drag-and-Drop staging retention and STA message pumping, enabled cross-directory FTP moves, fixed transfer progress reporting on FTP uploads/downloads and resumed transfers, and enabled Windows case-only renames.
- Fixed UTF-8 selection and undo/redo bounds in the text editor, cached search results for large files, blocked edits/replacements while read-only or confirming save, preserved concurrent edits made during async saves, improved XML/JSON formatting fidelity, made syntax highlighting cancellable on long minified lines, fixed `Escape` handling from Go-to-Line, and scoped image viewer drag-and-drop to its own viewport while releasing decoded memory on close.
- Fixed S3 multipart abort on explicit 4xx rejections and disabled pagination while the file picker is open; fixed FTP control-channel recovery, Unix block/char device listing, and IPv4/IPv6 passive fallback through proxies; fixed IPv6 SMB/NFS host validation and Windows drive cleanup.

### Core UI, Vault, Connections, RDP & VNC
- Made the full Appearance settings window directly accessible from Settings and the Command Palette.
- Fixed Windows non-root modal owner re-enabling across overlapping/nested dialogs, kept child windows open when the screensaver activates, fixed Linux tray handling when no system tray is available, hardened multi-instance `PeerSync` and background `pinned-tabs.json` persistence, and ensured pinned tabs cleanly finalize AI sessions and logs on exit.
- Implemented real Linux Wayland/X11 clipboard integration for Vault password copying with external-change detection, skipped unnecessary keyring helper spawns in `--temporary` mode, preserved remembered Vault v2 unlock state on missing key-file errors, routed Storage settings errors to the right column, and enforced strict symlink/size checks on profile JSON and recovery files.
- Sanitized untrusted/shared SSH catalogs, fixed password buffer zeroization on profile switches, hardened SSH/Serial/Named Pipe endpoint validation and protocol handler argument parsing, and aligned connection error protocol hints.
- Fixed RDP per-frame Vault requests, exposed workspace recovery UI when `rdp-workspace.json` is blocked, cleared secrets/grants when cancelling credentials or closing RDP settings, and added missing separate gateway password prompts.
- Fixed VNC Tight compression control parsing, VeNCrypt `X509Plain` selection and wire framing, multi-window Vault password delivery/cleanup, SSH-tunneled TLS certificate pinning, streaming ZRLE decompression limits, and VNC tab close selection.

### AI Assistant, Network Tools, Automation, Local Servers & Updates
- Scoped AI send consent strictly between chat-only and terminal modes, ensured `disable_all()` revokes all active UI leases and secrets, ran structural secret redaction before exact key masking, kept authenticated AI CLI proxy bridges alive for the full subprocess lifetime, and hardened command validation and SVG `<style>` CSS checks.
- Fixed Windows x64 ICMPv4 `IcmpSendEcho` ABI alignment, neutralized CSV/TSV formula injection, enabled direct IPv6 targets in Traceroute and Network Map, improved Linux traceroute parsing, cached/virtualized Ping Monitor multi-select tables, hardened WebView2 teardown, and resolved System32 PowerShell paths explicitly.
- Hardened macro hotkey dispatch, recording conflict recovery, macro call flattening byte limits, Win32 extended virtual key injection, DST-aware cron scheduling with process-group cleanup, atomic suspended Windows `ProcessTree` job assignment, and non-hanging piped child teardown.
- Hardened built-in NFSv3 (bounded RPC framing, connection limits, IPv6 bind, and bounded file descriptors), SSH (`authorized_keys` sanitization and process cleanup), VNC (inline refusal, post-auth desktop capture, and safe X11 capture), HTTP (transfer deadline), FTP (per-IP auth rate limiting and zeroized control reader), TFTP (no error amplification, per-IP caps, `.part` cleanup), and Telnet servers.
- Blocked silent automatic downloads in the incognito browser, enforced strict streaming ZIP limits and SHA-256 re-verification in Windows updates, enforced RPM signature/hash checks and `dnf downgrade` rollback in Fedora updates, and made background update downloads cancellable on exit.
- Synchronized with Fedora `6.28.0-1.fc45` from the same source tree.

## 6.28.0-1.fc45

### Terminal & SSH
- Added a dedicated, always-visible vertical scrollbar to the 50-command SSH history popup so long command lists remain accessible without overlapping copy buttons.
- Fixed a terminal crash when rendering emoji variation selectors (`U+FE0F`) at the bottom-right cell of the screen.
- Hardened bracketed paste, preserved SSH auto-reconnect after `reboot`, added per-session authentication nonces and coalesced background persistence for SSH command history, fixed `DECOM` cursor reporting and empty IME preedit recovery, and fixed long soft-wrapped search selections.
- Strengthened SSH host-key downgrade protection and IPv6/uppercase OpenSSH `known_hosts` matching, fixed shared non-blocking SSH session `EAGAIN` handling, SFTP deep directory traversal, `su` prompt detection, remote copy symlink/self-recursion protection, IPv6 proxy quoting, and local proxy bridge authentication.

### File Manager, Editor & Remote Storage
- Fixed local file and folder Move (`F6`) on Linux with full byte-verified bottom-up removal, preserved Unix file permissions on local copy, added native `.zip` extraction with traversal/symlink protection, fixed Unix read-only permission toggling, shared clipboard state across Commander panes, and enabled cross-directory FTP moves.
- Fixed UTF-8 selection/undo bounds in the text editor, cached search results for large files, blocked edits while read-only or confirming save, preserved concurrent edits during async saves, improved XML/JSON formatting, made syntax highlighting cancellable, fixed `Escape` from Go-to-Line, and scoped image viewer drops to its viewport.
- Fixed S3 multipart abort on 4xx rejections, FTP control-channel recovery, Unix block/char device listing, proxy passive fallback, and IPv6 SMB/NFS validation.

### Core UI, Vault, Connections, RDP & VNC
- Made the full Appearance settings window directly accessible from Settings and the Command Palette, disabled the non-functional Linux tray hide action so the window cannot be lost, bounded Wayland DnD offer maps and clipboard read deadlines, kept child windows open during screensaver, hardened `PeerSync` Unix lock publishing and `pinned-tabs.json` persistence, and finalized pinned tabs on exit.
- Implemented real Linux Wayland/X11 clipboard integration for Vault password copying with external-change detection, skipped unnecessary `secret-tool` spawns in `--temporary` mode, preserved Vault v2 remembered state on missing key-file errors, and hardened profile JSON and factor cleanup.
- Sanitized untrusted/shared SSH catalogs, fixed password zeroization on profile switches, hardened endpoint validation and protocol handler argument parsing, and aligned connection error hints.
- Fixed RDP per-frame Vault requests, exposed blocked workspace recovery UI, cleared secrets/grants on cancel/close, and fixed VNC Tight decoding, VeNCrypt `X509Plain`, SSH-tunneled TLS pinning, streaming ZRLE limits, and tab cleanup.

### AI Assistant, Network Tools, Automation, Local Servers & Updates
- Scoped AI send consent strictly between chat-only and terminal modes, revoked all leases/secrets on `disable_all()`, kept AI CLI proxy bridges alive during execution, and hardened secret redaction, command validation, and SVG CSS validation.
- Fixed Linux IPv4/IPv6 traceroute parsing, enabled direct IPv6 targets in Traceroute and Network Map, neutralized CSV/TSV formula injection, and cached/virtualized Ping Monitor tables.
- Hardened macro hotkeys, recording conflict recovery, byte-bounded flattening, Linux clipboard reading, DST-aware cron scheduling with process-group termination, and non-hanging piped child teardown.
- Hardened built-in NFSv3, SSH, VNC (including safe X11 capture), HTTP, FTP, TFTP, and Telnet servers.
- Blocked silent automatic downloads in the incognito browser, enforced RPM GPG/SHA-256 checks and `dnf downgrade` rollback in Fedora updates, added `O_NOFOLLOW` to browser cache guards, and made update downloads cancellable on exit.
- Synchronized with Windows `6.28.0.1` from the same source tree.

## 6.27.2.1

- Switched QUASAR Terminal licensing to Apache License 2.0 with mandatory `NOTICE` attribution.
- Renamed the Linux package and binary to `quasar-terminal` with seamless upgrade compatibility from `codebase-terminal`.
- Persisted the WebView2 HTTP tile cache across online map sessions (`cache/network-webview`) instead of discarding a temporary cache directory on close.
- Synchronized with Fedora `6.27.2-1.fc45` from the same source tree.

## 6.27.2-1.fc45

- Switched QUASAR Terminal licensing to Apache License 2.0 with mandatory `NOTICE` attribution.
- Renamed the Linux package and binary to `quasar-terminal` (with `Provides`/`Obsoletes` for `codebase-terminal` to upgrade existing installations seamlessly).
- Persisted the WebView2 HTTP tile cache across online map sessions (`cache/network-webview`).
- Synchronized with Windows `6.27.2.1` from the same source tree.

## 6.27.1.1

- Added event-driven UI wakeup (`WakeSender` / `WakeSyncSender`) for all SSH/local terminal PTY output and SFTP/FTP worker events so incoming data repaints immediately with zero polling delay while allowing the idle main loop to drop down to a 1 Hz housekeeping fallback (near-0% idle GPU/CPU usage when no transfer, macro, RDP session, or visible QUASAR animation is active).
- Refined `Files::has_active_transfer` so an open idle SFTP/SSH Explorer connection no longer forces 30 FPS background repaints.
- Synchronized with Fedora `6.27.1-1.fc45` from the same source tree.

## 6.27.1-1.fc45

- Added event-driven UI wakeup (`WakeSender` / `WakeSyncSender`) for all SSH/local terminal PTY output and SFTP/FTP worker events so incoming data repaints immediately with zero polling delay while allowing the idle main loop to drop down to a 1 Hz housekeeping fallback (near-0% idle GPU/CPU usage when no transfer, macro, RDP session, or visible QUASAR animation is active).
- Refined `Files::has_active_transfer` so an open idle SFTP/SSH Explorer connection no longer forces 30 FPS background repaints.
- Synchronized with Windows `6.27.1.1` from the same source tree.

## 6.27.0.1

- Increased the maximum horizontal width of the SSH Explorer sidebar up to 50% of the window width while preserving the default starting width, and saved/restored the last SSH Explorer width independently per connection.
- Added independent per-panel zoom (`Ctrl+Wheel`, `Ctrl++`, `Ctrl+-`, `Ctrl+0`) in both SSH Explorer and File Manager (scaling filenames, column headers, sizes, dates, and row heights proportionally) with per-connection persistence and automatic restoration.
- Optimized CPU and GPU usage across the application: paused the QUASAR welcome animation whenever switching to another tool, opening a modal, or minimizing/unfocusing the window (automatically resuming when QUASAR is visible and focused again if enabled in settings), replaced the unconditional 60/30 FPS global repaint loop with an adaptive activity-aware cadence, removed perpetual 60 FPS sidebar chevron pulsing, and capped AI panel animations and save banners to 30 FPS.
- Synchronized with Fedora `6.27.0-1.fc45` from the same source tree.

## 6.27.0-1.fc45

- Increased the maximum horizontal width of the SSH Explorer sidebar up to 50% of the window width while preserving the default starting width, and saved/restored the last SSH Explorer width independently per connection.
- Added independent per-panel zoom (`Ctrl+Wheel`, `Ctrl++`, `Ctrl+-`, `Ctrl+0`) in both SSH Explorer and File Manager (scaling filenames, column headers, sizes, dates, and row heights proportionally) with per-connection persistence and automatic restoration.
- Optimized CPU and GPU usage across the application: paused the QUASAR welcome animation whenever switching to another tool, opening a modal, or minimizing/unfocusing the window (automatically resuming when QUASAR is visible and focused again if enabled in settings), replaced the unconditional 60/30 FPS global repaint loop with an adaptive activity-aware cadence, removed perpetual 60 FPS sidebar chevron pulsing, and capped AI panel animations and save banners to 30 FPS.
- Synchronized with Windows `6.27.0.1` from the same source tree.

## 6.26.0.1

- Added sortable and resizable file tree columns in both SSH Explorer and File Manager: clicking any column header (`Name`, `Size`, `Modified`) toggles ascending/descending sort (`▲`/`▼`) while always keeping folders on top, right-aligned the `Size` column values and header, and added draggable column dividers in the header to resize columns smoothly.
- Added an up-directory navigation icon (`Icon::Up`) directly on the root folder row (`index 0`) in SSH Explorer and File Manager file trees.
- Fixed pressing `Escape` inside the Text Editor Find-Replace bubble so it closes the Find-Replace bubble (and returns focus to the editor) instead of closing the entire editor window, including in read-only files.
- Synchronized with Fedora `6.26.0-1.fc45` from the same source tree.

## 6.26.0-1.fc45

- Added sortable and resizable file tree columns in both SSH Explorer and File Manager: clicking any column header (`Name`, `Size`, `Modified`) toggles ascending/descending sort (`▲`/`▼`) while always keeping folders on top, right-aligned the `Size` column values and header, and added draggable column dividers in the header to resize columns smoothly.
- Added an up-directory navigation icon (`Icon::Up`) directly on the root folder row (`index 0`) in SSH Explorer and File Manager file trees.
- Fixed pressing `Escape` inside the Text Editor Find-Replace bubble so it closes the Find-Replace bubble (and returns focus to the editor) instead of closing the entire editor window, including in read-only files.
- Synchronized with Windows `6.26.0.1` from the same source tree.

## 6.25.2.1

- Organized the Text Editor Find-Replace bubble into three clean rows (Row 1: Find input, Paste from clipboard, Previous/Next buttons, and right-aligned Close button; Row 2: Case, Whole word, and Regex checkboxes; Row 3: Replace input, Replace, and Replace All buttons) and rendered directional match counts on active `↑`/`↓` buttons in slightly larger black text for maximum readability.
- Removed the misplaced "Close find and replace" item from the connection tab right-click context menu.
- Synchronized with Fedora `6.25.2-1.fc45` from the same source tree.

## 6.25.2-1.fc45

- Organized the Text Editor Find-Replace bubble into three clean rows (Row 1: Find input, Paste from clipboard, Previous/Next buttons, and right-aligned Close button; Row 2: Case, Whole word, and Regex checkboxes; Row 3: Replace input, Replace, and Replace All buttons) and rendered directional match counts on active `↑`/`↓` buttons in slightly larger black text for maximum readability.
- Removed the misplaced "Close find and replace" item from the connection tab right-click context menu.
- Synchronized with Windows `6.25.2.1` from the same source tree.

## 6.25.1.1

- Persisted pinned connection tabs across clean application shutdown (`pinned-tabs.json`) and automatically restored them immediately on startup.
- Fixed SSH Explorer disappearing and reappearing with broken layout when duplicating an SSH session or clicking `+` to open a new tab: inherited the source tab's SSH Explorer visibility onto the duplicated tab and kept the panel mounted with a connecting indicator while the session authenticates.
- Improved Text Editor `Ctrl+F` search usability: pressing `Ctrl+F` now focuses the Find input immediately with Find Next (`↓`) styled as the primary default action, kept the Case-sensitive checkbox directly before Whole word on the same line, and automatically inverted low-contrast foreground text inside search highlights and text selections so selected text always remains readable.
- Synchronized with Fedora `6.25.1-1.fc45` from the same source tree.

## 6.25.1-1.fc45

- Persisted pinned connection tabs across clean application shutdown (`pinned-tabs.json`) and automatically restored them immediately on startup.
- Fixed SSH Explorer disappearing and reappearing with broken layout when duplicating an SSH session or clicking `+` to open a new tab: inherited the source tab's SSH Explorer visibility onto the duplicated tab and kept the panel mounted with a connecting indicator while the session authenticates.
- Improved Text Editor `Ctrl+F` search usability: pressing `Ctrl+F` now focuses the Find input immediately with Find Next (`↓`) styled as the primary default action, kept the Case-sensitive checkbox directly before Whole word on the same line, and automatically inverted low-contrast foreground text inside search highlights and text selections so selected text always remains readable.
- Synchronized with Windows `6.25.1.1` from the same source tree.

## 6.25.0.1

- Swapped the dual-layer file copy progress bar in SSH Explorer and File Manager so the full-height bar tracks the currently copying file while the thin bottom strip tracks total copied bytes across the entire batch.
- Upgraded Text Editor Find-Replace navigation and controls: search navigation now starts strictly from the current cursor position without wrapping past boundaries, disables `↑` / `↓` when no matches exist in that direction, and displays compact directional match count badges (`1..99`, `99+`) in the top-right corner of the `↑` and `↓` buttons.
- Refined the Text Editor Find-Replace bubble and toolbar icons: removed the "From selection" button, added a Paste from clipboard icon button next to the Find field plus a double-click "Paste from clipboard" bubble, moved the match / replacement status badge (`Matches: N`, `Replaced X of Y`, `Replaced Y`) onto the right side of the bubble's top border, and redrew Undo/Redo toolbar icons as classic semicircular curved arrows.
- Improved SSH Explorer and File Manager usability: enabled same-directory Copy & Paste with automatic copy naming (`name - Copy`, `name - Copy (2)`) on both local and remote panels, fixed tree collapse and directory jumps after file operations by refreshing expanded branches in place without clearing the tree cache, and replaced inline tree creation with a centered modal Create File / Create Folder dialog (`Enter` to create, `Escape` to cancel).
- Upgraded the Group field in connection forms into an inline combobox with the dropdown chevron inside the right edge of the input, a left-aligned dropdown list matching the field width, automatic filtering while typing, and `Up`/`Down`/`Tab`/`Enter` keyboard completion.
- Enhanced connection tabs: added a Pin icon on the left of each tab (pinned tabs stay open on disconnect/close and are restored across restarts), tab renaming, double-click to reconnect disconnected tabs or activate connected ones, and a tab right-click context menu (`Pin`/`Unpin`, `Rename`, `Connect`/`Disconnect`, `Duplicate`, `Close`).
- Fixed automatic clipboard copy and the "Copied" cursor notification when selecting text with the mouse on both the SSH connecting log screen and inside SSH AI dialogue messages.
- Redesigned the SSH AI assistant panel: moved the Turn Off action to a right-aligned close (`×`) icon button in the header, displayed AI key/model errors in a centered error bubble, added a 10 px gap above the input box, styled the input box with white text on a black background and a 3 px orange border, and added a periodic clockwise border glint animation while idle and waiting for input.
- Paused the QUASAR welcome screen animation and repaint timers whenever terminal or RDP tabs are active or the window is minimized to avoid background CPU/GPU usage.
- Synchronized with Fedora `6.25.0-1.fc45` from the same source tree.

## 6.25.0-1.fc45

- Swapped the dual-layer file copy progress bar in SSH Explorer and File Manager so the full-height bar tracks the currently copying file while the thin bottom strip tracks total copied bytes across the entire batch.
- Upgraded Text Editor Find-Replace navigation and controls: search navigation now starts strictly from the current cursor position without wrapping past boundaries, disables `↑` / `↓` when no matches exist in that direction, and displays compact directional match count badges (`1..99`, `99+`) in the top-right corner of the `↑` and `↓` buttons.
- Refined the Text Editor Find-Replace bubble and toolbar icons: removed the "From selection" button, added a Paste from clipboard icon button next to the Find field plus a double-click "Paste from clipboard" bubble, moved the match / replacement status badge (`Matches: N`, `Replaced X of Y`, `Replaced Y`) onto the right side of the bubble's top border, and redrew Undo/Redo toolbar icons as classic semicircular curved arrows.
- Improved SSH Explorer and File Manager usability: enabled same-directory Copy & Paste with automatic copy naming (`name - Copy`, `name - Copy (2)`) on both local and remote panels, fixed tree collapse and directory jumps after file operations by refreshing expanded branches in place without clearing the tree cache, and replaced inline tree creation with a centered modal Create File / Create Folder dialog (`Enter` to create, `Escape` to cancel).
- Upgraded the Group field in connection forms into an inline combobox with the dropdown chevron inside the right edge of the input, a left-aligned dropdown list matching the field width, automatic filtering while typing, and `Up`/`Down`/`Tab`/`Enter` keyboard completion.
- Enhanced connection tabs: added a Pin icon on the left of each tab (pinned tabs stay open on disconnect/close and are restored across restarts), tab renaming, double-click to reconnect disconnected tabs or activate connected ones, and a tab right-click context menu (`Pin`/`Unpin`, `Rename`, `Connect`/`Disconnect`, `Duplicate`, `Close`).
- Fixed automatic clipboard copy and the "Copied" cursor notification when selecting text with the mouse on both the SSH connecting log screen and inside SSH AI dialogue messages.
- Redesigned the SSH AI assistant panel: moved the Turn Off action to a right-aligned close (`×`) icon button in the header, displayed AI key/model errors in a centered error bubble, added a 10 px gap above the input box, styled the input box with white text on a black background and a 3 px orange border, and added a periodic clockwise border glint animation while idle and waiting for input.
- Paused the QUASAR welcome screen animation and repaint timers whenever terminal or RDP tabs are active or the window is minimized to avoid background CPU/GPU usage.
- Synchronized with Windows `6.25.0.1` from the same source tree.

## 6.24.0.1

- Cleaned up all right-click context menus across all six languages: removed duplicate shortcut text from command labels (such as Cut/Copy/Paste in text editors and Move to other pane in File Manager) so shortcuts appear exclusively right-aligned, unified identical command labels across menus, and standardized the top command block order to `Open`, `Cut`, `Copy`, `Paste`, `Delete` followed by a separator and secondary groups.
- Fixed the dual-layer file copy progress indicator in SSH Explorer and File Manager so the full-height fill accurately tracks total copied bytes across the entire batch while the thin bottom progress line tracks the currently copying file (including multi-file batches, staging/read phases, and queues containing directories).
- Hardened SSH banner handshake retry logic: expanded retryable handshake error codes to include banner send and socket timeout errors, increased retry attempts and progressive cancellable backoff (up to 4 attempts), and added handshake retries for proxied SSH connections and transient TCP connect failures.
- Made the SSH connection log screen selectable with the mouse: dragging across connection output automatically copies the selected text to the clipboard with the standard "Copied" notification (plus right-click Copy), matching the main terminal behavior.
- Made the SSH terminal cursor noticeably bolder and clearly blinking (filled bold block with thick border and crisp blink rhythm, plus thicker underline and vertical bar styles).
- Added a left-to-right flowing color shimmer animation on confirmed AI commands while they are actively executing in SSH; the animation stops as soon as the command finishes and moves to the next confirmed command when executed.
- Added persisted zoom/scaling (`Ctrl+Wheel`, `Ctrl++`, `Ctrl+-`, `Ctrl+0`) for the SSH AI assistant panel (scaling dialogue messages, command rows and buttons, and the input bar together, saved per profile with average fallback for new windows).
- Styled the AI dialogue Cancel button with white text on an orange background for clear visual contrast.
- Converted the Text Editor Find-Replace panel into a floating bubble anchored to the top-right corner of the text area so opening Find-Replace no longer expands the top toolbar; the bubble can be dragged by any empty area, double-clicking empty space resets its position to top-right, and reopening always starts at top-right.
- Synchronized with Fedora `6.24.0-1.fc45` from the same source tree.

## 6.24.0-1.fc45

- Cleaned up all right-click context menus across all six languages: removed duplicate shortcut text from command labels (such as Cut/Copy/Paste in text editors and Move to other pane in File Manager) so shortcuts appear exclusively right-aligned, unified identical command labels across menus, and standardized the top command block order to `Open`, `Cut`, `Copy`, `Paste`, `Delete` followed by a separator and secondary groups.
- Fixed the dual-layer file copy progress indicator in SSH Explorer and File Manager so the full-height fill accurately tracks total copied bytes across the entire batch while the thin bottom progress line tracks the currently copying file (including multi-file batches, staging/read phases, and queues containing directories).
- Hardened SSH banner handshake retry logic: expanded retryable handshake error codes to include banner send and socket timeout errors, increased retry attempts and progressive cancellable backoff (up to 4 attempts), and added handshake retries for proxied SSH connections and transient TCP connect failures.
- Made the SSH connection log screen selectable with the mouse: dragging across connection output automatically copies the selected text to the clipboard with the standard "Copied" notification (plus right-click Copy), matching the main terminal behavior.
- Made the SSH terminal cursor noticeably bolder and clearly blinking (filled bold block with thick border and crisp blink rhythm, plus thicker underline and vertical bar styles).
- Added a left-to-right flowing color shimmer animation on confirmed AI commands while they are actively executing in SSH; the animation stops as soon as the command finishes and moves to the next confirmed command when executed.
- Added persisted zoom/scaling (`Ctrl+Wheel`, `Ctrl++`, `Ctrl+-`, `Ctrl+0`) for the SSH AI assistant panel (scaling dialogue messages, command rows and buttons, and the input bar together, saved per profile with average fallback for new windows).
- Styled the AI dialogue Cancel button with white text on an orange background for clear visual contrast.
- Converted the Text Editor Find-Replace panel into a floating bubble anchored to the top-right corner of the text area so opening Find-Replace no longer expands the top toolbar; the bubble can be dragged by any empty area, double-clicking empty space resets its position to top-right, and reopening always starts at top-right.
- Synchronized with Windows `6.24.0.1` from the same source tree.

## 6.23.0.1

- Improved SSH handshake reliability: added multi-address fallback and automatic retries with cancellable backoff on transient pre-banner disconnects (`[Session(-13)] Failed getting banner`), added handshake socket timeouts to prevent blocking hangs, cleared stale connection/prompt state on failure, and eliminated duplicate protocol wrapping in SSH error messages while adding a clear explanation for banner disconnects.
- Redesigned the SSH connecting screen into a full-screen black terminal view with soft green monospace output streaming the live connection transcript (dialing, banner exchange, host key verification, authentication, shell, and SFTP); on connection failure, the complete server dialog and error remain visible in the window, and once connected, the interactive terminal session replaces it seamlessly.
- Standardized all right-click context menus across the application (SSH Explorer, File Manager panels, Text Editor, single-line inputs, SSH terminal, saved connection cards, connection groups, macros, and Password Vault) into Windows-standard command groups with separators, explicit keyboard shortcut labels, and matching keyboard bindings (`Ctrl+X`/`C`/`V`/`A`, `Ctrl+Shift+N`, `Ctrl+D`, `Enter`, `Alt+Enter`, `F2`, `F5`/`Ctrl+R`, `Del`).
- Centered the percentage label horizontally and vertically inside the update download progress bar.
- Replaced the file copy progress indicator in SSH Explorer and File Manager with a single unified dual-bar indicator: a dark full-height bar representing total copied size with centered total percentage, paired with a thin bright bar tracking each individual file.
- Synchronized with Fedora `6.23.0-1.fc45` from the same source tree.

## 6.23.0-1.fc45

- Improved SSH handshake reliability: added multi-address fallback and automatic retries with cancellable backoff on transient pre-banner disconnects (`[Session(-13)] Failed getting banner`), added handshake socket timeouts to prevent blocking hangs, cleared stale connection/prompt state on failure, and eliminated duplicate protocol wrapping in SSH error messages while adding a clear explanation for banner disconnects.
- Redesigned the SSH connecting screen into a full-screen black terminal view with soft green monospace output streaming the live connection transcript (dialing, banner exchange, host key verification, authentication, shell, and SFTP); on connection failure, the complete server dialog and error remain visible in the window, and once connected, the interactive terminal session replaces it seamlessly.
- Standardized all right-click context menus across the application (SSH Explorer, File Manager panels, Text Editor, single-line inputs, SSH terminal, saved connection cards, connection groups, macros, and Password Vault) into standard command groups with separators, explicit keyboard shortcut labels, and matching keyboard bindings (`Ctrl+X`/`C`/`V`/`A`, `Ctrl+Shift+N`, `Ctrl+D`, `Enter`, `Alt+Enter`, `F2`, `F5`/`Ctrl+R`, `Del`).
- Centered the percentage label horizontally and vertically inside the update download progress bar.
- Replaced the file copy progress indicator in SSH Explorer and File Manager with a single unified dual-bar indicator: a dark full-height bar representing total copied size with centered total percentage, paired with a thin bright bar tracking each individual file.
- Synchronized with Windows `6.23.0.1` from the same source tree.

## 6.22.0.1

- Stored AI assistant API keys in the encrypted password vault (with automatic migration of existing saved keys once unlocked) so AI keys persist reliably across version updates and platforms.
- Added a visual "New AI session started" divider between previous and new AI conversations per SSH connection while keeping prior session context excluded from new LLM requests.
- Fixed the 3D orange "CONNECTING...." glyph swarm animation in SSH tabs so it stays visible through initial terminal resize and invisible control sequences until the first visible character renders in the terminal.
- Positioned the "Text copied to clipboard" notification next to the mouse pointer (left and below the cursor, automatically flipping right and/or above near screen edges so it always remains readable).
- Displayed each grouped server's group name in small font directly on the top-left border of its card on the QUASAR welcome map.
- Computed and applied the average saved zoom level per zoom area (SSH terminal, SSH Explorer, and Text Editor) automatically whenever opening a new window or connection without its own saved zoom.
- Added standard Windows Explorer context menu actions and keyboard shortcuts to SSH Explorer (and File Manager panes): Copy (`Ctrl+C`), Cut (`Ctrl+X`), Paste (`Ctrl+V`), Delete (`Delete`/`F8` with confirmation dialog), Rename (`F2`), Open (`Enter`), Edit (`F3`/`F4`), Refresh (`F5`/`Ctrl+R`), Create Folder (`F7`), Select All (`Ctrl+A`), Search (`Ctrl+F`), and Parent Directory (`Backspace`).
- Fixed the File Manager delete (and rename/archive/permissions) confirmation dialog ownership so it always stays visible in front of the File Manager window instead of dropping behind the main window.
- Made the Delete button the default action on `Enter` in the File Manager delete confirmation dialog.
- Fixed clicking a connection group in the File Manager top panel endpoint dropdown so expanding a group no longer collapses the entire dropdown menu.
- Added a styled save status badge in the local and remote Text Editor: "Saving" (orange text on black background) while writing, switching to "Saved" (green) and smoothly fading out over 3 seconds once complete.
- Added a floating "Paste from clipboard" bubble on double-click in SSH terminal text areas: clicking the bubble pastes from the clipboard and dismisses it, while clicking outside dismisses it without pasting.
- Synchronized with Fedora `6.22.0-1.fc45` from the same source tree.

## 6.22.0-1.fc45

- Stored AI assistant API keys in the encrypted password vault so AI keys persist reliably across RPM updates and sessions on Linux.
- Added a visual "New AI session started" divider between previous and new AI conversations per SSH connection while keeping prior session context excluded from new LLM requests.
- Fixed the 3D orange "CONNECTING...." glyph swarm animation in SSH tabs so it stays visible through initial terminal resize and invisible control sequences until the first visible character renders in the terminal.
- Positioned the "Text copied to clipboard" notification next to the mouse pointer (left and below the cursor, automatically flipping right and/or above near screen edges so it always remains readable).
- Displayed each grouped server's group name in small font directly on the top-left border of its card on the QUASAR welcome map.
- Computed and applied the average saved zoom level per zoom area (SSH terminal, SSH Explorer, and Text Editor) automatically whenever opening a new window or connection without its own saved zoom.
- Added standard file-explorer context menu actions and keyboard shortcuts to SSH Explorer (and File Manager panes): Copy (`Ctrl+C`), Cut (`Ctrl+X`), Paste (`Ctrl+V`), Delete (`Delete`/`F8` with confirmation dialog), Rename (`F2`), Open (`Enter`), Edit (`F3`/`F4`), Refresh (`F5`/`Ctrl+R`), Create Folder (`F7`), Select All (`Ctrl+A`), Search (`Ctrl+F`), and Parent Directory (`Backspace`).
- Fixed the File Manager delete (and rename/archive/permissions) confirmation dialog ownership so it always stays visible in front of the File Manager window.
- Made the Delete button the default action on `Enter` in the File Manager delete confirmation dialog.
- Fixed clicking a connection group in the File Manager top panel endpoint dropdown so expanding a group no longer collapses the entire dropdown menu.
- Added a styled save status badge in the local and remote Text Editor: "Saving" (orange text on black background) while writing, switching to "Saved" (green) and smoothly fading out over 3 seconds once complete.
- Added a floating "Paste from clipboard" bubble on double-click in SSH terminal text areas: clicking the bubble pastes from the clipboard and dismisses it, while clicking outside dismisses it without pasting.
- Synchronized with Windows `6.22.0.1` from the same source tree.

## 6.21.0.1

- Automatically returned keyboard focus to the "Ask AI" input field in SSH terminals as soon as the AI assistant finishes responding.
- Styled the "Ask AI" input bar with an orange background and crisp white text for clear visual distinction.
- Persisted sanitized AI assistant conversations per SSH connection profile across restarts and reconnects (`ai-chats.json`).
- Added automatic SSH reconnection every 5 seconds after a server reboot while the tab remains open, with a pulsing green tab indicator when the connection is restored until the user switches back to that tab.
- Added a living 3D Matrix-style orange glyph swarm animation ("CONNECTING....") with dynamically pulsing height when connecting to saved SSH, RDP, and VNC connections.
- Automatically copied mouse-drag text selections in terminals, the text editor, and selectable labels to the clipboard, displaying a brief "Text copied to clipboard" notification in all six supported languages.
- Added full IPv6 support across network utilities and connections: ICMPv6 ping and traceroute (Windows `Icmp6SendEcho2` and Linux `ping -6`), IPv6 port scanner ranges/CIDRs, IPv6 SSH reachability checks, IPv6 reverse DNS, IPv6 proxy/OpenSSH/VNC/SMB/NFS/Wake-on-LAN addressing, and IPv6 terminal highlighting.
- Synchronized with Fedora `6.21.0-1.fc45` from the same source tree.

## 6.21.0-1.fc45

- Automatically returned keyboard focus to the "Ask AI" input field in SSH terminals as soon as the AI assistant finishes responding.
- Styled the "Ask AI" input bar with an orange background and crisp white text for clear visual distinction.
- Persisted sanitized AI assistant conversations per SSH connection profile across restarts and reconnects (`ai-chats.json`).
- Added automatic SSH reconnection every 5 seconds after a server reboot while the tab remains open, with a pulsing green tab indicator when the connection is restored until the user switches back to that tab.
- Added a living 3D Matrix-style orange glyph swarm animation ("CONNECTING....") with dynamically pulsing height when connecting to saved SSH, RDP, and VNC connections.
- Automatically copied mouse-drag text selections in terminals, the text editor, and selectable labels to the clipboard, displaying a brief "Text copied to clipboard" notification in all six supported languages.
- Added full IPv6 support across network utilities and connections: ICMPv6 ping and traceroute (`ping -6`), IPv6 port scanner ranges/CIDRs, IPv6 SSH reachability checks, IPv6 reverse DNS, IPv6 proxy/OpenSSH/VNC/SMB/NFS/Wake-on-LAN addressing, and IPv6 terminal highlighting.
- Synchronized with Windows `6.21.0.1` from the same source tree.

## 6.20.1.1

- Stretched the framed SSH host key fingerprint block in the changed-key confirmation dialog to the right edge of the dialog form.
- Fixed the Settings dropdown menu popup initial height so it opens without an unnecessary vertical scrollbar on desktop window sizes.
- Fixed the SSH Explorer address bar row layout so the directory and file tree renders properly and stays anchored to the top of the panel instead of centering the address bar.
- Redrew the Text Editor "Start of document" and "End of document" toolbar icons as a horizontal bar with an arrow pointing into it.
- Synchronized the SSH terminal working directory when navigating directories in SSH Explorer while "Follow terminal" is enabled, using safe POSIX path quoting and loop prevention.
- Synchronized with Fedora `6.20.1-1.fc45` from the same source tree.

## 6.20.1-1.fc45

- Fixed the Settings dropdown menu popup initial height on Fedora GNOME Wayland so all entries appear without a vertical scrollbar on desktop window sizes.
- Fixed the SSH Explorer address bar row layout so the directory and file tree renders properly and stays anchored to the top of the panel instead of centering the address bar.
- Stretched the framed SSH host key fingerprint block in the changed-key confirmation dialog to the right edge of the dialog form.
- Redrew the Text Editor "Start of document" and "End of document" toolbar icons as a horizontal bar with an arrow pointing into it.
- Synchronized the SSH terminal working directory when navigating directories in SSH Explorer while "Follow terminal" is enabled, using safe POSIX path quoting and loop prevention.
- Synchronized with Windows `6.20.1.1` from the same source tree.

## 6.20.0.2

- Simplified the changed SSH host key prompt: display the saved and new fingerprints side by side and ask whether to trust the new key instead of requiring manual fingerprint re-entry.
- Fixed copy and paste in text fields, added standard Cut/Copy/Paste/Select All right-click context menus on text inputs, enabled `Ctrl+Insert`/`Shift+Insert`/`Shift+Delete`, and fixed clipboard actions in immediate native child windows.
- Expanded the Settings dropdown menu to fit desktop screen height so all entries are shown without an unnecessary vertical scrollbar.
- Fixed Text Editor `Ctrl+F` search navigation (`Enter`/`Shift+Enter`, `F3`/`Shift+F3`, and toolbar buttons) to jump and scroll immediately to the active match with distinct active-match highlighting.
- Added a dropdown button on the right side of the SSH Explorer address bar that lists up to 20 recently entered directories.
- Synchronized with Fedora `6.20.0-1.fc45` from the same source tree.

## 6.20.0.1

- Simplified the changed SSH host key prompt: display the saved and new fingerprints side by side and ask whether to trust the new key instead of requiring manual fingerprint re-entry.
- Fixed copy and paste in text fields, added standard Cut/Copy/Paste/Select All right-click context menus on text inputs, enabled `Ctrl+Insert`/`Shift+Insert`/`Shift+Delete`, and fixed clipboard actions in immediate native child windows.
- Expanded the Settings dropdown menu to fit desktop screen height so all entries are shown without an unnecessary vertical scrollbar.
- Fixed Text Editor `Ctrl+F` search navigation (`Enter`/`Shift+Enter`, `F3`/`Shift+F3`, and toolbar buttons) to jump and scroll immediately to the active match with distinct active-match highlighting.
- Added a dropdown button on the right side of the SSH Explorer address bar that lists up to 20 recently entered directories.

## 6.20.0-1.fc45

- Fixed copy and paste on Wayland by integrating clipboard selection directly into the main-thread `wl_data_device` bridge, added standard Cut/Copy/Paste/Select All right-click context menus on text inputs, and enabled `Ctrl+Insert`/`Shift+Insert`/`Shift+Delete`.
- Fixed the spinning/busy startup mouse cursor on GNOME Wayland by consuming startup activation tokens (`XDG_ACTIVATION_TOKEN` / `DESKTOP_STARTUP_ID`) and resetting the window pointer to the default cursor on creation and pointer enter.
- Expanded the Settings dropdown menu to fit desktop screen height so all entries are shown without an unnecessary vertical scrollbar on Fedora.
- Simplified the changed SSH host key prompt: display the saved and new fingerprints side by side and ask whether to trust the new key instead of requiring manual fingerprint re-entry.
- Fixed Text Editor `Ctrl+F` search navigation (`Enter`/`Shift+Enter`, `F3`/`Shift+F3`, and toolbar buttons) to jump and scroll immediately to the active match with distinct active-match highlighting.
- Added a dropdown button on the right side of the SSH Explorer address bar that lists up to 20 recently entered directories.
- Synchronized with Windows `6.20.0.2` from the same source tree.

## 6.19.0.1

- Fixed SSH last-50 command history recording after `sudo su`, including root shell prompts, Tab-completed commands, wrapped terminal lines, and bracketed paste input.
- Added a "Refresh directory" action to the right-click context menus in SSH Explorer and File Manager, and added a reconnect button to the SSH tab top toolbar.
- Made the SSH bottom status bar CPU load indicator clickable to open an expandable CPU load chart with a 0–100% grid, load threshold guides, timestamps, min/avg/max summary, and hover readout.
- Synchronized with Fedora `6.19.0-1.fc45` from the same source tree.

## 6.19.0-1.fc45

- Added native bi-directional Wayland drag-and-drop between QUASAR (SSH Explorer and File Manager) and desktop applications such as GNOME Files (Nautilus) and Chrome (`text/uri-list` and `x-special/gnome-copied-files`).
- Fixed SSH last-50 command history recording after `sudo su`, including root shell prompts, Tab-completed commands, wrapped terminal lines, and bracketed paste input.
- Added a "Refresh directory" action to the right-click context menus in SSH Explorer and File Manager, and added a reconnect button to the SSH tab top toolbar.
- Made the SSH bottom status bar CPU load indicator clickable to open an expandable CPU load chart with a 0–100% grid, load threshold guides, timestamps, min/avg/max summary, and hover readout.
- Synchronized with Windows `6.19.0.1` from the same source tree.

## 6.18.2.2

- Fixed the spinning/busy mouse cursor remaining active after application startup or after unlocking the password vault (both manual unlock and automatic unlock).
- Improved Windows Credential Manager integration reliability: isolated `--temporary` sessions from the system credential store, cleaned up stale saved passwords for all vault formats and newly recreated vaults, preserved key-file errors when enabling saved credentials, kept the Password Vault settings window open when opened explicitly via Settings or the Command Palette, and prevented background sync events from clearing fields in the unlock dialog.
- Synchronized with Fedora `6.18.2-1.fc45` from the same source tree.

## 6.18.2.1

- Fixed the spinning/busy mouse cursor remaining active after application startup or after unlocking the password vault (both manual unlock and automatic unlock).
- Improved Windows Credential Manager integration reliability: isolated `--temporary` sessions from the system credential store, cleaned up stale saved passwords for all vault formats and newly recreated vaults, preserved key-file errors when enabling saved credentials, kept the Password Vault settings window open when opened explicitly via Settings or the Command Palette, and prevented background sync events from clearing fields in the unlock dialog.

## 6.18.2-1.fc45

- Fixed the spinning/busy startup cursor on GNOME Wayland after launching QUASAR.
- Improved GNOME Keyring integration reliability: recovered cleanly from duplicate keyring entries, isolated `--temporary` sessions from the system credential store, cleaned up stale saved passwords across all vault formats, preserved key-file errors when enabling saved credentials, kept the Password Vault settings window open when opened explicitly via Settings or the Command Palette, and avoided background keyring prompts during external sync.

## 6.18.1.1

- Show the system credential store checkbox when creating a vault as well as when opening one. Selecting it on first use saves the master password after the vault is created.
- Place the checkbox next to the master password fields so it remains easy to find when key file fields are also shown.

## 6.18.1-1.fc45

- Added opt-in master password storage in GNOME Keyring. QUASAR checks for a saved password before showing the unlock dialog and falls back to manual entry when it cannot unlock the vault.
- Show the system credential store checkbox below the password fields when creating or opening a vault. Vaults protected by key files still require a valid key file.
- Added a setting to save or remove the master password from GNOME Keyring while the vault is open.

## 6.18.0.1

- Added opt-in master password storage in Windows Credential Manager. QUASAR tries the saved password before showing the unlock dialog and falls back to manual entry if the password is missing or outdated.
- Added a setting to save or remove the master password from Windows Credential Manager. Vaults protected by key files still require a valid key file.

## 6.17.6.1

- Improved modal and auto-sized dialog sizing so unexpected initial compositor resizes or small content overflows do not disable automatic height or clip action buttons.
- Synchronized with Fedora `6.17.6-1.fc45` from the same source tree.

## 6.17.6-1.fc45

- Fixed GNOME Wayland client-side decoration (CSD) frame synchronization for child windows so reopened windows preserve their exact saved inner size instead of shrinking by the frame border size.
- Fixed modal dialog auto-height and bottom action button clipping on GNOME Wayland (including `Restore tabs` and confirmation dialogs), with `xdg_toplevel` parent attachment and `xdg_dialog_v1` modality.
- Improved update monitoring reliability: failed startup or periodic checks retry with short exponential backoff, re-check immediately when proxy credentials or route settings change, use GitHub API `ETag` (`304 Not Modified`) caching, and parse release entries individually.
- Ordinary windows restore their saved size; modal confirmations block other QUASAR windows until dismissed; single-click selects and double-click opens saved SSH connections.

## 6.17.5.1

- Improved update monitoring reliability: failed startup or periodic checks now retry with short exponential backoff instead of waiting 15 minutes, and re-check immediately once proxy credentials or route settings become ready.
- Added GitHub API `ETag` (`If-None-Match` / `304 Not Modified`) caching and standard API headers to reduce unauthenticated rate-limit failures, and made release list parsing resilient to individual malformed entries.
