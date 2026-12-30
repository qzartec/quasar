# QUASAR Terminal — Release Notes

## 6.45.0.1

Terminal toolbar reorganization with two-way SSH settings synchronization, unified iconography across all command bars, a redesigned SSH Tunnels list manager, OS accessibility adaptation, and unified cross-platform auto-update support.

### Interface
- **Streamlined Terminal Toolbar & Settings Sync**: Moves text encoding and output highlighting controls into the terminal **Settings** menu, synchronizes terminal compatibility, encoding, and highlight preferences two-way with the SSH connection profile card, places **Session Log** right next to **Command History**, and moves **Add Macro** inside the **Macros** menu.
- **Unified Vector Iconography**: Unifies icons across all application toolbars—matching the file-list **Edit** button in SSH Explorer and Dual-Pane File Manager to the **Text Editor** icon—adds color accents to the **AI Assistant** icon, and refreshes **Reconnect**, **SSH Tunnels**, **Ports & Services**, **Command Palette**, **Vault**, **Select All**, **Paste**, and **Image Viewer** icons.
- **Quick Commands Naming**: Renames snippet menus, buttons, and search keywords to **Quick commands** across all six interface languages (`en`, `ru`, `de`, `es`, `fr`, `zh`) while preserving all saved items and workflows.
- **OS Accessibility Support**: Detects system reduced-motion and high-contrast preferences on Windows and Linux to improve visual contrast, focus visibility, and motion comfort across dialogs and panels.

### Terminal
- **SSH Tunnels List & Management Window**: Replaces the single-tunnel popup with a dedicated **SSH Tunnels** window displaying active and saved port forwards in a scrollable list with **Add**, **Delete**, per-row removal, empty-state guidance, and an inline creation form.

### Updates & Platform
- **Unified Multi-Platform Release Auto-Update**: Prepares the built-in updater on Windows, Fedora, and generic Linux/Ubuntu to discover and install updates from both legacy per-platform releases and upcoming unified `vX.Y.Z` cross-platform GitHub Releases starting in the next release.
- Synchronized with Fedora `6.45.0-1.fc45` from the same source tree.

## 6.45.0-1.fc45

Terminal toolbar reorganization with two-way SSH settings synchronization, unified iconography across all command bars, a redesigned SSH Tunnels list manager, OS accessibility adaptation, and unified cross-platform auto-update support.

### Interface
- **Streamlined Terminal Toolbar & Settings Sync**: Moves text encoding and output highlighting controls into the terminal **Settings** menu, synchronizes terminal compatibility, encoding, and highlight preferences two-way with the SSH connection profile card, places **Session Log** right next to **Command History**, and moves **Add Macro** inside the **Macros** menu.
- **Unified Vector Iconography**: Unifies icons across all application toolbars—matching the file-list **Edit** button in SSH Explorer and Dual-Pane File Manager to the **Text Editor** icon—adds color accents to the **AI Assistant** icon, and refreshes **Reconnect**, **SSH Tunnels**, **Ports & Services**, **Command Palette**, **Vault**, **Select All**, **Paste**, and **Image Viewer** icons.
- **Quick Commands Naming**: Renames snippet menus, buttons, and search keywords to **Quick commands** across all six interface languages (`en`, `ru`, `de`, `es`, `fr`, `zh`) while preserving all saved items and workflows.
- **OS Accessibility Support**: Detects system reduced-motion and high-contrast preferences on Windows and Linux to improve visual contrast, focus visibility, and motion comfort across dialogs and panels.

### Terminal
- **SSH Tunnels List & Management Window**: Replaces the single-tunnel popup with a dedicated **SSH Tunnels** window displaying active and saved port forwards in a scrollable list with **Add**, **Delete**, per-row removal, empty-state guidance, and an inline creation form.

### Updates & Platform
- **Unified Multi-Platform Release Auto-Update**: Prepares the built-in updater on Windows, Fedora, and generic Linux/Ubuntu to discover and install updates from both legacy per-platform releases and upcoming unified `vX.Y.Z` cross-platform GitHub Releases starting in the next release.
- Synchronized with Windows `6.45.0.1` from the same source tree.

## 6.44.0.1

Major reliability, self-healing, telemetry, and workspace ergonomics release featuring unified automatic session recovery across SSH, RDP, VNC, and file protocols, a dedicated Processes & Telemetry window with 2×4 Braille charts, a tile-based Tools launcher with an active-tools taskbar, grouped split-tab framing, built-in Troy Disk Auditor `v0.12.0`, and broad interface responsiveness refinements.

### Stability & Self-Healing
- **Unified Auto-Reconnect & Dead-Peer Detection**: Adds immediate retry with jittered exponential backoff, separate offline and post-authentication flap guards, and OS-level TCP keepalive across SSH, VNC, RDP, and remote file sessions.
- **Resilient Profile Storage & Automatic Backups**: Retries transient file-sharing locks on Windows and automatically saves `.bak` snapshots before overwriting valid JSON profiles, with safe quarantine recovery for damaged files.
- **Self-Healing FTP/FTPS & S3 Transfers**: Transparently reconnects on `421` or mid-transfer disconnects, resumes streams via `REST`/`MDTM` or `Range`/`If-Match`, isolates single-file S3 upload errors, and adds in-place STS token refresh without losing the active directory.
- **Vault, Shared Catalog & Updater Hardening**: Prevents transient sharing errors from locking an open Vault, adds a 4-second Linux keyring timeout, caches last-known-good shared connection catalogs, and adds sticky proxy/direct routing and transactional rollback protection for updates.
- **VNC 2K/4K Performance**: Adds Tight Solid/JPEG incremental rendering and a non-blocking reconnect overlay.

### Interface & Telemetry
- **Processes & Telemetry Window**: Adds an independent native window (via the SSH toolbar **Monitoring** toggle or status-bar **Processes** shortcut) with 2×4 Braille charts (CPU, RAM/SWAP, mirrored Disk R/W, mirrored Net/Tunnel RX/TX), sortable/filterable process table, and distinct `SIGTERM` / `SIGKILL` confirmation actions.
- **Tile-Based Tools Menu & Active Tools Taskbar**: Opens a square-tile Tools launcher to the right of the left navigation rail with dedicated vector icons; open tools appear as taskbar icons between Tools and Settings with active highlighting and `▲`/`▼` overflow stepping arrows.
- **Grouped Split Tabs & One-Click Cancel**: Automatically reorders non-adjacent tabs into a contiguous block when united into a split layout, wraps united tabs in a dark-green grouping frame across 75–175% DPI, and places a top-right close button on the frame to cancel the split while keeping all tabs open.
- **Streamlined SSH Terminal Toolbar, Session Logs & Permissions**: Refines toolbar icons and Session Log recording (with **Open logs folder** and TXT full-buffer export), adds a bidirectional octal/checkbox/symbolic Permissions dialog in SSH Explorer, adds WinRM reconnect, and opens the terminal highlight rules editor from the highlight button context menu.

### Built-in Disk Auditor (`v0.12.0`)
- **Sunburst & Legend Parity**: Adopts the complete sunburst donut palette, sector labels, callout cards, and 8-category file-type legend card across all six languages (`ru`, `en`, `de`, `es`, `fr`, `zh`) with accurate folded-tail file counts.
- **Full Linux Btrfs Subvolume Scanning**: Traverses disjoint same-pool and nested Btrfs subvolumes during same-filesystem scans (both local and remote SSH) while continuing to block foreign filesystems, overmounts, and cyclic bind mounts.
- **Full Interactive Remote Workflow**: Wires subfolder rescan (`F5` / Rescan Folder), remote delete retry through the active remote backend, deferred owner indexing, modal blocking and option preservation in the Backup dialog, and automatic retry of failed remote destination browse requests.

### Bug Fixes
- **Navigation, Menus & Controls**: Excludes the active external-agent emergency revoke badge from the Windows titlebar drag region, keeps multi-select filter dropdowns and session log menus open on checkbox clicks, prevents `Escape` from closing dialogs while an inner popup or combo box is open, preserves explicitly opened upward submenus across pointer motion, fixes keyboard/automation activation of split-group close, and restores foreground focus from the Windows system tray.
- **Sessions, Commands & Tools**: Automatically switches to the Sessions view when opening, reopening, restoring, or focusing tabs without clearing active RDP selection; fixes Reconnect for live local/serial/WinRM tabs; adds a close button to detached SSH Explorer panels; opens the profile editor when duplicating non-SSH sidebar entries; wires all Command Palette settings commands with policy-disabled row guards; implements `Enter`, `Ctrl+D`, `F2`, and `Del` in the Macro Manager; syncs discarded Output Triggers; fixes overlapping cell context menus in the IP Port Scanner; targets the VNC child window on fullscreen exit; ensures idle repainting for Topology XLSX export and Ping Monitor CSV import/export; keeps S3 Download/Delete buttons visible for long keys; clamps root-row local navigation to mount roots; hides unsupported Pause/Restore controls on File Manager transfer cards; and wires external-edit conflict and smartcard touch dialogs for independent SSH file-manager panes.
- **Non-Fedora Linux Updates**: Enables GitHub release update checks with release notes on Ubuntu and other non-Fedora Linux distributions.
- Synchronized with Fedora `6.44.0-1.fc45` from the same source tree.

## 6.44.0-1.fc45

Major reliability, self-healing, telemetry, and workspace ergonomics release featuring unified automatic session recovery across SSH, RDP, VNC, and file protocols, a dedicated Processes & Telemetry window with 2×4 Braille charts, a tile-based Tools launcher with an active-tools taskbar, grouped split-tab framing, built-in Troy Disk Auditor `v0.12.0`, and broad interface responsiveness refinements.

### Stability & Self-Healing
- **Unified Auto-Reconnect & Dead-Peer Detection**: Adds immediate retry with jittered exponential backoff, separate offline and post-authentication flap guards, and OS-level TCP keepalive across SSH, VNC, RDP, and remote file sessions.
- **Resilient Profile Storage & Automatic Backups**: Retries transient file-sharing locks on Windows and automatically saves `.bak` snapshots before overwriting valid JSON profiles, with safe quarantine recovery for damaged files.
- **Self-Healing FTP/FTPS & S3 Transfers**: Transparently reconnects on `421` or mid-transfer disconnects, resumes streams via `REST`/`MDTM` or `Range`/`If-Match`, isolates single-file S3 upload errors, and adds in-place STS token refresh without losing the active directory.
- **Vault, Shared Catalog & Updater Hardening**: Prevents transient sharing errors from locking an open Vault, adds a 4-second Linux keyring timeout, caches last-known-good shared connection catalogs, and adds sticky proxy/direct routing and transactional rollback protection for updates.
- **VNC 2K/4K Performance**: Adds Tight Solid/JPEG incremental rendering and a non-blocking reconnect overlay.

### Interface & Telemetry
- **Processes & Telemetry Window**: Adds an independent native window (via the SSH toolbar **Monitoring** toggle or status-bar **Processes** shortcut) with 2×4 Braille charts (CPU, RAM/SWAP, mirrored Disk R/W, mirrored Net/Tunnel RX/TX), sortable/filterable process table, and distinct `SIGTERM` / `SIGKILL` confirmation actions.
- **Tile-Based Tools Menu & Active Tools Taskbar**: Opens a square-tile Tools launcher to the right of the left navigation rail with dedicated vector icons; open tools appear as taskbar icons between Tools and Settings with active highlighting and `▲`/`▼` overflow stepping arrows.
- **Grouped Split Tabs & One-Click Cancel**: Automatically reorders non-adjacent tabs into a contiguous block when united into a split layout, wraps united tabs in a dark-green grouping frame across 75–175% DPI, and places a top-right close button on the frame to cancel the split while keeping all tabs open.
- **Streamlined SSH Terminal Toolbar, Session Logs & Permissions**: Refines toolbar icons and Session Log recording (with **Open logs folder** and TXT full-buffer export), adds a bidirectional octal/checkbox/symbolic Permissions dialog in SSH Explorer, adds WinRM reconnect, and opens the terminal highlight rules editor from the highlight button context menu.

### Built-in Disk Auditor (`v0.12.0`)
- **Sunburst & Legend Parity**: Adopts the complete sunburst donut palette, sector labels, callout cards, and 8-category file-type legend card across all six languages (`ru`, `en`, `de`, `es`, `fr`, `zh`) with accurate folded-tail file counts.
- **Full Linux Btrfs Subvolume Scanning**: Traverses disjoint same-pool and nested Btrfs subvolumes during same-filesystem scans (both local and remote SSH) while continuing to block foreign filesystems, overmounts, and cyclic bind mounts.
- **Full Interactive Remote Workflow**: Wires subfolder rescan (`F5` / Rescan Folder), remote delete retry through the active remote backend, deferred owner indexing, modal blocking and option preservation in the Backup dialog, and automatic retry of failed remote destination browse requests.

### Bug Fixes
- **Navigation, Menus & Controls**: Excludes the active external-agent emergency revoke badge from the Windows titlebar drag region, keeps multi-select filter dropdowns and session log menus open on checkbox clicks, prevents `Escape` from closing dialogs while an inner popup or combo box is open, preserves explicitly opened upward submenus across pointer motion, fixes keyboard/automation activation of split-group close, and restores foreground focus from the Windows system tray.
- **Sessions, Commands & Tools**: Automatically switches to the Sessions view when opening, reopening, restoring, or focusing tabs without clearing active RDP selection; fixes Reconnect for live local/serial/WinRM tabs; adds a close button to detached SSH Explorer panels; opens the profile editor when duplicating non-SSH sidebar entries; wires all Command Palette settings commands with policy-disabled row guards; implements `Enter`, `Ctrl+D`, `F2`, and `Del` in the Macro Manager; syncs discarded Output Triggers; fixes overlapping cell context menus in the IP Port Scanner; targets the VNC child window on fullscreen exit; ensures idle repainting for Topology XLSX export and Ping Monitor CSV import/export; keeps S3 Download/Delete buttons visible for long keys; clamps root-row local navigation to mount roots; hides unsupported Pause/Restore controls on File Manager transfer cards; and wires external-edit conflict and smartcard touch dialogs for independent SSH file-manager panes.
- **Non-Fedora Linux Updates**: Enables GitHub release update checks with release notes on Ubuntu and other non-Fedora Linux distributions.
- Synchronized with Windows `6.44.0.1` from the same source tree.

## 6.43.4.1

### Bug Fixes
- **Navigation, Menus & Window Controls**: Fixes Windows titlebar hit-testing over the active external-agent emergency revoke badge, keeps multi-select filter dropdowns and session log option menus open on checkbox clicks, prevents `Escape` from closing dialogs while an inner popup or combo box is open, preserves explicitly opened upward submenus across pointer motion, fixes keyboard/automation activation of the split-group close button, and restores proper foreground focus from the Windows system tray.
- **Sessions, Tabs & Commands**: Automatically switches to the Sessions view when opening, reopening, restoring, or focusing tabs without clearing active RDP selection; fixes Reconnect for live local/serial/WinRM tabs, adds a close button to detached SSH Explorer panels, opens the profile editor instead of immediately launching when duplicating non-SSH entries in the sidebar, adds a context-menu entry to open the terminal highlight rules editor, fixes Settings window IDs for Output Triggers, Asciicast Player, and Summon Hotkey, and wires all Command Palette settings commands with policy-disabled row guards.
- **Macros, Triggers & AI Assistant**: Implements `Enter`, `Ctrl+D`, `F2`, and `Del` shortcuts in the Macro Manager, prevents empty terminal macro dropdowns while busy, syncs discarded Output Triggers back to open tabs, and refines Stop/Send/Save/Retry states in the AI Assistant UI.
- **Network Tools, Protocols & File Management**: Fixes overlapping cell context menus in the IP Port Scanner, targets the VNC child window when exiting fullscreen and enables Disconnect while connecting, separates `SIGTERM` from `SIGKILL` in the Remote Processes kill confirmation modal, ensures idle repainting for Topology XLSX export and Ping Monitor CSV import/export, enables `Enter` in Traceroute and disables Reply on ended SSH tunnels, prevents 3D topology dragging through the host details card, keeps S3 object Download/Delete buttons visible for long keys, clamps root-row local navigation to mount roots, hides unsupported Pause/Restore controls on File Manager transfer cards, and displays external-edit conflict and smartcard touch dialogs for independent SSH file-manager panes.
- **Built-in Disk Auditor (`v0.12.0`)**: Wires subfolder rescan (`F5` / Rescan Folder), remote delete retry through the active remote backend, deferred owner indexing button, backup dialog modal blocking with options preservation and error retention, hides unavailable Restore buttons when no restore handler is registered, and retries failed remote destination browse requests without stale error caching.
- Synchronized with Fedora `6.43.4-1.fc45` from the same source tree.

## 6.43.4-1.fc45

### Bug Fixes
- **Navigation, Menus & Window Controls**: Fixes Windows titlebar hit-testing over the active external-agent emergency revoke badge, keeps multi-select filter dropdowns and session log option menus open on checkbox clicks, prevents `Escape` from closing dialogs while an inner popup or combo box is open, preserves explicitly opened upward submenus across pointer motion, fixes keyboard/automation activation of the split-group close button, and restores proper foreground focus from the Windows system tray.
- **Sessions, Tabs & Commands**: Automatically switches to the Sessions view when opening, reopening, restoring, or focusing tabs without clearing active RDP selection; fixes Reconnect for live local/serial/WinRM tabs, adds a close button to detached SSH Explorer panels, opens the profile editor instead of immediately launching when duplicating non-SSH entries in the sidebar, adds a context-menu entry to open the terminal highlight rules editor, fixes Settings window IDs for Output Triggers, Asciicast Player, and Summon Hotkey, and wires all Command Palette settings commands with policy-disabled row guards.
- **Macros, Triggers & AI Assistant**: Implements `Enter`, `Ctrl+D`, `F2`, and `Del` shortcuts in the Macro Manager, prevents empty terminal macro dropdowns while busy, syncs discarded Output Triggers back to open tabs, and refines Stop/Send/Save/Retry states in the AI Assistant UI.
- **Network Tools, Protocols & File Management**: Fixes overlapping cell context menus in the IP Port Scanner, targets the VNC child window when exiting fullscreen and enables Disconnect while connecting, separates `SIGTERM` from `SIGKILL` in the Remote Processes kill confirmation modal, ensures idle repainting for Topology XLSX export and Ping Monitor CSV import/export, enables `Enter` in Traceroute and disables Reply on ended SSH tunnels, prevents 3D topology dragging through the host details card, keeps S3 object Download/Delete buttons visible for long keys, clamps root-row local navigation to mount roots, hides unsupported Pause/Restore controls on File Manager transfer cards, and displays external-edit conflict and smartcard touch dialogs for independent SSH file-manager panes.
- **Built-in Disk Auditor (`v0.12.0`)**: Wires subfolder rescan (`F5` / Rescan Folder), remote delete retry through the active remote backend, deferred owner indexing button, backup dialog modal blocking with options preservation and error retention, hides unavailable Restore buttons when no restore handler is registered, and retries failed remote destination browse requests without stale error caching.
- Synchronized with Windows `6.43.4.1` from the same source tree.

## 6.43.3.1

### Tools
- **Built-in Disk Auditor `v0.10.0` Sunburst & Legend Parity**: Synchronizes the embedded Disk Auditor crates with standalone `v0.10.0`, adopting the exact unmodified sunburst donut palette, sector labels, callout cards, and file-type breakdown legend card with full six-language localization (`ru`, `en`, `de`, `es`, `fr`, `zh`) and consistent luminance detection.
- Synchronized with Fedora `6.43.3-1.fc45` from the same source tree.

## 6.43.3-1.fc45

### Tools
- **Built-in Disk Auditor `v0.10.0` Sunburst & Legend Parity**: Synchronizes the embedded Disk Auditor crates with standalone `v0.10.0`, adopting the exact unmodified sunburst donut palette, sector labels, callout cards, and file-type breakdown legend card with full six-language localization (`ru`, `en`, `de`, `es`, `fr`, `zh`) and consistent luminance detection.
- Synchronized with Windows `6.43.3.1` from the same source tree.

## 6.43.2.4

### Tools
- **Built-in Disk Auditor `v0.10.0` Sunburst & Legend Parity**: Synchronizes the embedded Disk Auditor crates with standalone `v0.10.0`, adopting the exact unmodified sunburst donut palette, sector labels, callout cards, and file-type breakdown legend card with full six-language localization (`ru`, `en`, `de`, `es`, `fr`, `zh`) and consistent luminance detection.

## 6.43.2.3

### Bug Fixes
- **Disk Auditor Full Btrfs Subvolume Scanning**: Fixes same-filesystem scans on Linux Btrfs volumes (such as scanning `/` when `/home` or other subvolumes live on separate Btrfs subvolumes of the same storage pool) silently skipping sibling and nested subvolumes; now traverses disjoint same-pool subvolumes and unmounted nested subvolumes while continuing to block foreign filesystems, overmounts, and cyclic bind mounts (in both local scans and remote SSH scans).
- **Disk Auditor Aggregated Tail File Count**: Fixes sunburst legend file-count summaries counting folded tail buckets (`AGGREGATED_TAIL`) as a single file instead of summing their full `file_count` when `soft_node_cap` is reached.
- Synchronized with Fedora `6.43.2-3.fc45` from the same source tree.

## 6.43.2-3.fc45

### Bug Fixes
- **Disk Auditor Full Btrfs Subvolume Scanning**: Fixes same-filesystem scans on Linux Btrfs volumes (such as scanning `/` when `/home` or other subvolumes live on separate Btrfs subvolumes of the same storage pool) silently skipping sibling and nested subvolumes; now traverses disjoint same-pool subvolumes and unmounted nested subvolumes while continuing to block foreign filesystems, overmounts, and cyclic bind mounts (in both local scans and remote SSH scans).
- **Disk Auditor Aggregated Tail File Count**: Fixes sunburst legend file-count summaries counting folded tail buckets (`AGGREGATED_TAIL`) as a single file instead of summing their full `file_count` when `soft_node_cap` is reached.
- Synchronized with Windows `6.43.2.3` from the same source tree.

## 6.43.2.2

### Bug Fixes
- **Update Check on Non-Fedora Linux Distributions**: Fixes Settings -> Check for updates falsely reporting that the latest version is installed on Ubuntu and other non-Fedora Linux distributions or source builds; now queries GitHub Releases, displays available updates with release notes, and opens the verified release page in the system browser.
- Synchronized with Fedora `6.43.2-2.fc45` from the same source tree.

## 6.43.2-2.fc45

### Bug Fixes
- **Update Check on Non-Fedora Linux Distributions**: Fixes Settings -> Check for updates falsely reporting that the latest version is installed on Ubuntu and other non-Fedora Linux distributions or source builds; now queries GitHub Releases, displays available updates with release notes, and opens the verified release page in the system browser.
- Synchronized with Windows `6.43.2.2` from the same source tree.

## 6.43.2.1

Interface and workflow refinement release adding a tile-based Tools launcher with a left-rail active tools taskbar, grouped split-tab framing with one-click split cancellation, predefined Local Console card fixes, and an updated built-in Disk Auditor (`v0.9.0`).

### Interface
- **Tile-Based Tools Menu & Active Tools Taskbar**: Opens a square-tile Tools launcher to the right of the left navigation rail with dedicated vector icons for all built-in tools; open tools appear as taskbar icons between Tools and Settings with white active highlighting, `▲`/`▼` active-selection stepping arrows on overflow, disabled arrow states at list boundaries, and pixel-accurate hitboxes across 75–175% DPI.
- **Grouped Split Tabs & One-Click Cancel**: Automatically reorders non-adjacent tabs into a contiguous block when united into a split layout, wraps the united tabs in a dark-green grouping frame with zero edge clipping across 75–175% DPI, and places a top-right close button on the frame to cancel the split while keeping all tabs open.
- **Predefined Local Console Card**: Fixes clicking the Local Console connection card to open a local console tab directly and removes Edit and Delete actions for this predefined entry.

### Tools
- **Built-in Disk Auditor `v0.9.0`**: Updates the embedded disk auditor engine and remote backup adapters (SSH/SFTP, FTP/FTPS, S3, SMB/local) to `v0.9.0`.
- Synchronized with Fedora `6.43.2-1.fc45` from the same source tree.

## 6.43.2-1.fc45

Interface and workflow refinement release adding a tile-based Tools launcher with a left-rail active tools taskbar, grouped split-tab framing with one-click split cancellation, predefined Local Console card fixes, and an updated built-in Disk Auditor (`v0.9.0`).

### Interface
- **Tile-Based Tools Menu & Active Tools Taskbar**: Opens a square-tile Tools launcher to the right of the left navigation rail with dedicated vector icons for all built-in tools; open tools appear as taskbar icons between Tools and Settings with white active highlighting, `▲`/`▼` active-selection stepping arrows on overflow, disabled arrow states at list boundaries, and pixel-accurate hitboxes across 75–175% DPI.
- **Grouped Split Tabs & One-Click Cancel**: Automatically reorders non-adjacent tabs into a contiguous block when united into a split layout, wraps the united tabs in a dark-green grouping frame with zero edge clipping across 75–175% DPI, and places a top-right close button on the frame to cancel the split while keeping all tabs open.
- **Predefined Local Console Card**: Fixes clicking the Local Console connection card to open a local console tab directly and removes Edit and Delete actions for this predefined entry.

### Tools
- **Built-in Disk Auditor `v0.9.0`**: Updates the embedded disk auditor engine and remote backup adapters (SSH/SFTP, FTP/FTPS, S3, SMB/local) to `v0.9.0`.
- Synchronized with Windows `6.43.2.1` from the same source tree.

## 6.43.1.3

Major reliability, self-healing, and interface update featuring automatic session recovery across SSH, RDP, VNC, and file protocols, a dedicated Processes & Telemetry window with Braille charts, and streamlined terminal toolbars.

### Stability
- **Unified Auto-Reconnect & Dead-Peer Detection**: Adds immediate retry with jittered exponential backoff, separate offline and post-authentication flap guards, and OS-level TCP keepalive across SSH, VNC, RDP, and remote file sessions.
- **Resilient Profile Storage & Automatic Backups**: Retries transient file-sharing locks on Windows and automatically saves `.bak` snapshots before overwriting valid JSON profiles, with safe quarantine recovery for damaged files.
- **Self-Healing FTP/FTPS & S3 Transfers**: Transparently reconnects on `421` or mid-transfer disconnects, resumes streams via `REST`/`MDTM` or `Range`/`If-Match`, isolates single-file S3 upload errors, and adds in-place STS token refresh without losing the active directory.
- **Vault, Shared Catalog & Updater Hardening**: Prevents transient I/O sharing errors from locking an open Vault, caches last-known-good shared connection catalogs with parallel per-location timeouts, and adds sticky proxy/direct routing and transactional rollback protection for updates.

### Interface
- **Processes & Telemetry Window**: Adds a top-toolbar **Monitoring** toggle, status-bar **Processes** shortcut, and an independent native window with 2×4 Braille charts (CPU, RAM/SWAP, mirrored Disk R/W, mirrored Net/Tunnel RX/TX), sortable/filterable process table, and `SIGTERM`/`SIGKILL` confirmation.
- **Streamlined SSH Terminal Toolbar & Session Logs**: Refines toolbar icons (segmented Disk Auditor donut, red Record icon, plug-and-arrow Reconnect, `UTF` badge, bidirectional Port Forward, search-only mode while searching, inline Snippets help, and AI settings prompt) and simplifies Session Log recording with **Open logs folder** and TXT full-buffer export.
- **SSH Explorer, Permissions & Navigation**: Adds smooth Refresh, zipper Archive, open-box Extract, and shield-keyhole Permissions icons, a bidirectional octal/checkbox/symbolic Permissions dialog, and renames Error log to **Session log** across all six languages.

### Terminal
- **Safe SSH Reconnect Restoration**: Preserves working directory, scrollback tail markers, and desired port-forward rules across reconnect attempts while ensuring interrupted commands are never auto-replayed after reconnection.
- **WinRM Reconnect & Recording Safety**: Adds one-click reconnect support for WinRM tabs and retains captured terminal recordings in the built-in player even if saving the file to disk fails.

### Network
- **Multi-Protocol Proxy & Tunnel Reliability**: Unifies proxy connection deadlines with cancellable DNS, multi-IP fallback, fast pre-tunnel retry, explicit SOCKS5/SOCKS4/HTTP error diagnostics, and automatic tunnel reconnect scheduling.
- **VNC Wide-Rectangles & Seamless Reconnect**: Decodes 2K/4K Tight Solid Fill and JPEG rectangles, keeps the last VNC frame visible behind a non-blocking reconnect overlay (including fullscreen), and switches VNC TLS and SSH jump relays from busy sleep loops to native OS `poll`.

### Performance
- **Incremental VNC Rendering & Local Servers**: Updates VNC frames incrementally via partial texture uploads with reused cursor textures, moves local NFS reads/writes to a multi-threaded blocking pool without per-packet sync stalls, and adds write-progress stall timeouts to the local HTTP server.
- **Non-Blocking Background I/O & Monitor Pooling**: Moves session saves and workspace force-replace off the UI thread, deduplicates remote monitor pollers per host, removes heavy `/proc/*/exe` scans from the 2-second loop, and wraps Linux keyring queries in a 4-second timeout.

### Security
- **Structured Secret-Free Diagnostics**: Upgrades connection error diagnostics with structured stage/category classification, eliminates false-positive TLS/NLA/gateway misclassifications, and caps/redacts CLI diagnostic output so secrets never leak.
- **Bounded Cryptography & Process Isolation**: Caps Argon2 memory, passes, and parallelism when decoding PPK keys, guards DNS probes in air-gapped environments, and attaches CLI subprocesses cleanly to OS job objects without thread-enumeration heuristics.

### Bug Fixes
- **Port Forwards, Jump Hosts & Run-on-Hosts**: Wraps blocking SFTP/channel close calls in bounded timeouts, pumps active port forwards during oneshot commands, fixes UDP socket placeholder leaks, and reports immediate socket errors in Run-on-Hosts with hop context instead of waiting for a 600-second timeout.
- **Clipboard, Modal Focus & Update Cleanup**: Prevents VNC Extended Clipboard notifications from wiping clipboard text, adds an automatic stuck-timeout guard for external modal overlays, and fixes agent IPC shutdown hangs on aborted pipes.
- Synchronized with Fedora `6.43.1-3.fc45` from the same source tree.

## 6.43.1-3.fc45

Major reliability, self-healing, and interface update featuring automatic session recovery across SSH, RDP, VNC, and file protocols, a dedicated Processes & Telemetry window with Braille charts, and streamlined terminal toolbars.

### Stability
- **Unified Auto-Reconnect & Dead-Peer Detection**: Adds immediate retry with jittered exponential backoff, separate offline and post-authentication flap guards, and OS-level TCP keepalive across SSH, VNC, RDP, and remote file sessions.
- **Resilient Profile Storage & Automatic Backups**: Retries transient file-sharing locks and automatically saves `.bak` snapshots before overwriting valid JSON profiles, with safe quarantine recovery for damaged files.
- **Self-Healing FTP/FTPS & S3 Transfers**: Transparently reconnects on `421` or mid-transfer disconnects, resumes streams via `REST`/`MDTM` or `Range`/`If-Match`, isolates single-file S3 upload errors, and adds in-place STS token refresh without losing the active directory.
- **Vault, Shared Catalog & Updater Hardening**: Prevents transient I/O sharing errors from locking an open Vault, caches last-known-good shared connection catalogs with parallel per-location timeouts, and adds sticky proxy/direct routing for updates.

### Interface
- **Processes & Telemetry Window**: Adds a top-toolbar **Monitoring** toggle, status-bar **Processes** shortcut, and an independent native window with 2×4 Braille charts (CPU, RAM/SWAP, mirrored Disk R/W, mirrored Net/Tunnel RX/TX), sortable/filterable process table, and `SIGTERM`/`SIGKILL` confirmation.
- **Streamlined SSH Terminal Toolbar & Session Logs**: Refines toolbar icons (segmented Disk Auditor donut, red Record icon, plug-and-arrow Reconnect, `UTF` badge, bidirectional Port Forward, search-only mode while searching, inline Snippets help, and AI settings prompt) and simplifies Session Log recording with **Open logs folder** and TXT full-buffer export.
- **SSH Explorer, Permissions & Navigation**: Adds smooth Refresh, zipper Archive, open-box Extract, and shield-keyhole Permissions icons, a bidirectional octal/checkbox/symbolic Permissions dialog, and renames Error log to **Session log** across all six languages.

### Terminal
- **Safe SSH Reconnect Restoration**: Preserves working directory, scrollback tail markers, and desired port-forward rules across reconnect attempts while ensuring interrupted commands are never auto-replayed after reconnection.
- **WinRM Reconnect & Recording Safety**: Adds one-click reconnect support for WinRM tabs and retains captured terminal recordings in the built-in player even if saving the file to disk fails.

### Network
- **Multi-Protocol Proxy & Tunnel Reliability**: Unifies proxy connection deadlines with cancellable DNS, multi-IP fallback, fast pre-tunnel retry, explicit SOCKS5/SOCKS4/HTTP error diagnostics, and automatic tunnel reconnect scheduling.
- **VNC Wide-Rectangles & Seamless Reconnect**: Decodes 2K/4K Tight Solid Fill and JPEG rectangles, keeps the last VNC frame visible behind a non-blocking reconnect overlay (including fullscreen), and switches VNC TLS and SSH jump relays from busy sleep loops to native OS `poll`.

### Performance
- **Incremental VNC Rendering & Local Servers**: Updates VNC frames incrementally via partial texture uploads with reused cursor textures, moves local NFS reads/writes to a multi-threaded blocking pool without per-packet sync stalls, and adds write-progress stall timeouts to the local HTTP server.
- **Non-Blocking Background I/O & Linux Keyring Guard**: Moves session saves and workspace force-replace off the UI thread, deduplicates remote monitor pollers per host, removes heavy `/proc/*/exe` scans from the 2-second loop, and wraps Linux keyring and Wayland helper calls in bounded timeouts.

### Security
- **Structured Secret-Free Diagnostics**: Upgrades connection error diagnostics with structured stage/category classification, eliminates false-positive TLS/NLA/gateway misclassifications, and caps/redacts CLI diagnostic output so secrets never leak.
- **Bounded Cryptography & Process Cleanup**: Caps Argon2 memory, passes, and parallelism when decoding PPK keys, guards DNS probes in air-gapped environments, and prevents post-reap `SIGKILL` signals on Unix process groups.

### Bug Fixes
- **Port Forwards, Jump Hosts & Run-on-Hosts**: Wraps blocking SFTP/channel close calls in bounded timeouts, pumps active port forwards during oneshot commands, fixes UDP socket placeholder leaks, and reports immediate socket errors in Run-on-Hosts with hop context instead of waiting for a 600-second timeout.
- **Clipboard, Modal Focus & Agent IPC**: Prevents VNC Extended Clipboard notifications from wiping clipboard text, adds an automatic stuck-timeout guard for external modal overlays, and fixes agent IPC shutdown hangs on aborted pipes.
- Synchronized with Windows `6.43.1.3` from the same source tree.

## 6.43.1.1

### Interface & Usability
- **SSH Terminal Toolbar**: Segmented donut icon for Disk Auditor, red Record icon, removed Copy Mode and Highlight Rules Editor buttons, standard plug-and-arrow Reconnect icon, `UTF` Encoding badge, bidirectional Port Forward icon, non-animated History button, search-only toolbar mode while Search is open, **Add macro** tooltip, empty-state message with **Open macros window** button, inline Snippets help, and AI button opening Settings when unconfigured before enabling the AI pane.
- **Session Log Menu**: Continuous recording phrasing, inline frequent-sync checkbox, **Open logs folder** action, and simplified TXT-only full-buffer export.
- **Monitoring & Processes Window (`htop` + 2×4 Braille Dashboard)**: Top-toolbar **Monitoring** toggle icon, right-aligned close button and **Processes** hyperlink on the status bar, and an independent native Processes & Telemetry window with fixed-box 2×4 subpixel Braille charts (CPU, RAM/SWAP, mirrored Disk R/W, mirrored Net/Tunnel RX/TX), sortable/filterable process table, and `SIGTERM`/`SIGKILL` confirmation modal.
- **SSH Explorer & Left Menu**: Smooth circular Refresh icon, removed **Open file panels** from SSH Explorer, zipper Archive / open-box Extract / shield-keyhole Permissions icons, bidirectional octal <-> checkbox <-> symbolic Permissions dialog, removed Scheduler from the left rail, and renamed Error log to **Session log** across all six languages.

## 6.43.1-1.fc45

### Interface & Usability
- **SSH Terminal Toolbar**: Segmented donut icon for Disk Auditor, red Record icon, removed Copy Mode and Highlight Rules Editor buttons, standard plug-and-arrow Reconnect icon, `UTF` Encoding badge, bidirectional Port Forward icon, non-animated History button, search-only toolbar mode while Search is open, **Add macro** tooltip, empty-state message with **Open macros window** button, inline Snippets help, and AI button opening Settings when unconfigured before enabling the AI pane.
- **Session Log Menu**: Continuous recording phrasing, inline frequent-sync checkbox, **Open logs folder** action, and simplified TXT-only full-buffer export.
- **Monitoring & Processes Window (`htop` + 2×4 Braille Dashboard)**: Top-toolbar **Monitoring** toggle icon, right-aligned close button and **Processes** hyperlink on the status bar, and an independent native Processes & Telemetry window with fixed-box 2×4 subpixel Braille charts (CPU, RAM/SWAP, mirrored Disk R/W, mirrored Net/Tunnel RX/TX), sortable/filterable process table, and `SIGTERM`/`SIGKILL` confirmation modal.
- **SSH Explorer & Left Menu**: Smooth circular Refresh icon, removed **Open file panels** from SSH Explorer, zipper Archive / open-box Extract / shield-keyhole Permissions icons, bidirectional octal <-> checkbox <-> symbolic Permissions dialog, removed Scheduler from the left rail, and renamed Error log to **Session log** across all six languages.

## 6.43.0.1

**New in QUASAR Terminal — Built-in Troy Disk Auditor:** an interactive sunburst disk-space analyzer and cross-protocol backup/cleanup tool for Local drives, SMB, SSH, SFTP, FTP/FTPS, and S3. **How to launch:** click the full-color **Troy Disk Auditor** icon on the toolbar in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.

### Highlights
- **[feat] Built-in Troy Disk Auditor (How to Launch)**: Analyze local and remote storage visually with an interactive sunburst map and perform cross-protocol Copy, zero-temp streaming ZIP64 Backup with descriptive naming, verified Move, or Delete across **Local, SMB, SSH, SFTP, FTP/FTPS, and S3** directly inside QUASAR. Launch it anytime via the full-color **Troy Disk Auditor** button on the toolbar in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.
- **[feat] Unified Appearance Setup Wizard & Interactive Glyph Swarm**: Replaces the legacy Appearance window with the unified interactive setup wizard directly from the Appearance menu, featuring a live language-selection glyph swarm that tracks the cursor and orbits hovered language cards.

### Interface
- **Reachability Dots for All Saved Connection Types**: Extends the left-side reachability indicator dot and background monitoring in the Saved Connections list to FTP/FTPS/SFTP, AWS S3, VNC, Telnet/TCP, SMB, and NFS alongside SSH and RDP.
- **File Type Column in SSH Explorer & File Manager**: Adds a resizable, sortable **Type** column before **Size** across SSH Explorer and both File Manager panes across all six interface languages.
- **Single Batch Transfer Task & Green Completion Button**: Groups multi-file drag-and-drop transfers into a single aggregate task card and displays a highlighted green **DONE. Close** button once all tasks finish cleanly.
- **Predictable Child Window Stacking**: Keeps short-lived utility and settings windows (Error Logs, Settings, Password Vault, forms) above the main window while making long-running workspace windows (PING, Port Scanner, File Manager, Troy Disk Auditor, Editor, RDP/VNC, detached tabs) independent taskbar windows that can hide behind the main window and restore on re-click.
- **SSH Clipboard Paste Default Action**: Makes **As is** the default `Enter` action in the SSH clipboard paste confirmation dialog (preserving `[PROD]` safeguards).
- **Explicit Script Approval in AI Assistant**: Adds an inline **Allow** button on the right side of AI Assistant commands blocked by the script/interpreter policy while keeping secret-protection checks and automatic-mode restrictions enforced.

### Bug Fixes & Performance
- **Plain FTP Connection & Protocol-Aware Auth Prompts**: Fixes plain FTP password loops when a server rejects Explicit FTPS (`AUTH TLS`) with `530`, adds a one-click **Connect without encryption (FTP)** retry button, and displays protocol-accurate **FTP/FTPS** or **SFTP** auth dialog titles.
- **Immediate Secret-Free Error Logs**: Wires immediate connection lifecycle and error logging into **Settings -> Data & Diagnostics -> Error Logs** across all 10 connection types without leaking credentials.
- **Password Vault Update After Auth Retry**: Fixes saving an updated password to the encrypted Password Vault after authentication retries.
- **SSH Quick Menus (`Shift` / `Alt` Hold & Double-Tap)**: Restores Shift and Alt hold and double-tap quick menus in SSH terminals on `egui 0.38.1` and filters standalone modifier keys from terminal input.
- **Engine Upgrade (`egui`/`eframe 0.38.1`, `wgpu 30.0.2`)**: Upgrades the full workspace GUI stack and adds pooled remote transports and live SSH session scanning for Troy Disk Auditor.

## 6.43.0-1.fc45

**New in QUASAR Terminal — Built-in Troy Disk Auditor:** an interactive sunburst disk-space analyzer and cross-protocol backup/cleanup tool for Local drives, SMB, SSH, SFTP, FTP/FTPS, and S3. **How to launch:** click the full-color **Troy Disk Auditor** icon on the toolbar in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.

### Highlights
- **[feat] Built-in Troy Disk Auditor (How to Launch)**: Analyze local and remote storage visually with an interactive sunburst map and perform cross-protocol Copy, zero-temp streaming ZIP64 Backup with descriptive naming, verified Move, or Delete across **Local, SMB, SSH, SFTP, FTP/FTPS, and S3** directly inside QUASAR. Launch it anytime via the full-color **Troy Disk Auditor** button on the toolbar in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.
- **[feat] Unified Appearance Setup Wizard & Interactive Glyph Swarm**: Replaces the legacy Appearance window with the unified interactive setup wizard directly from the Appearance menu, featuring a live language-selection glyph swarm that tracks the cursor and orbits hovered language cards.

### Interface
- **Reachability Dots for All Saved Connection Types**: Extends the left-side reachability indicator dot and background monitoring in the Saved Connections list to FTP/FTPS/SFTP, AWS S3, VNC, Telnet/TCP, SMB, and NFS alongside SSH and RDP.
- **File Type Column in SSH Explorer & File Manager**: Adds a resizable, sortable **Type** column before **Size** across SSH Explorer and both File Manager panes across all six interface languages.
- **Single Batch Transfer Task & Green Completion Button**: Groups multi-file drag-and-drop transfers into a single aggregate task card and displays a highlighted green **DONE. Close** button once all tasks finish cleanly.
- **Predictable Child Window Stacking**: Keeps short-lived utility and settings windows (Error Logs, Settings, Password Vault, forms) above the main window while making long-running workspace windows (PING, Port Scanner, File Manager, Troy Disk Auditor, Editor, RDP/VNC, detached tabs) independent taskbar windows that can hide behind the main window and restore on re-click.
- **SSH Clipboard Paste Default Action**: Makes **As is** the default `Enter` action in the SSH clipboard paste confirmation dialog (preserving `[PROD]` safeguards).
- **Explicit Script Approval in AI Assistant**: Adds an inline **Allow** button on the right side of AI Assistant commands blocked by the script/interpreter policy while keeping secret-protection checks and automatic-mode restrictions enforced.

### Bug Fixes & Performance
- **Plain FTP Connection & Protocol-Aware Auth Prompts**: Fixes plain FTP password loops when a server rejects Explicit FTPS (`AUTH TLS`) with `530`, adds a one-click **Connect without encryption (FTP)** retry button, and displays protocol-accurate **FTP/FTPS** or **SFTP** auth dialog titles.
- **Immediate Secret-Free Error Logs**: Wires immediate connection lifecycle and error logging into **Settings -> Data & Diagnostics -> Error Logs** across all 10 connection types without leaking credentials.
- **Password Vault Update After Auth Retry**: Fixes saving an updated password to the encrypted Password Vault after authentication retries.
- **SSH Quick Menus (`Shift` / `Alt` Hold & Double-Tap)**: Restores Shift and Alt hold and double-tap quick menus in SSH terminals on `egui 0.38.1` and filters standalone modifier keys from terminal input.
- **Engine Upgrade (`egui`/`eframe 0.38.1`) & GNOME Wayland CSD Stability**: Upgrades the full workspace GUI stack and eliminates Wayland CSD window shrink drift on reopen.
- Synchronized with Windows `6.43.0.1` from the same source tree.

## 6.42.1.9

**New in QUASAR Terminal — Built-in Troy Disk Auditor:** an interactive sunburst disk-space analyzer and cross-protocol backup/cleanup tool for Local drives, SMB, SSH, SFTP, FTP/FTPS, and S3. **How to launch:** click the color **Troy Disk Auditor** icon on the toolbar in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.

### Highlights
- **[feat] Built-in Troy Disk Auditor (How to Launch)**: Analyze local and remote storage visually with an interactive sunburst map and perform cross-protocol Copy, zero-temp streaming ZIP64 Backup, verified Move, or Delete across Local, SMB, SSH, SFTP, FTP/FTPS, and S3 without leaving QUASAR. Open it from the color **Troy Disk Auditor** toolbar button in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.

### Interface
- **Reachability Dots for All Saved Connection Types**: Extends the left-side reachability indicator dot and background monitoring in the Saved Connections list to FTP/FTPS/SFTP, AWS S3, VNC, Telnet/TCP, SMB, and NFS alongside SSH and RDP.
- **File Type Column in SSH Explorer & File Manager**: Adds a resizable, sortable **Type** column before **Size** across SSH Explorer and both File Manager panes, displaying localized file types across all six languages.
- **Single Batch Transfer Task & Clear Completion Button**: Groups multi-file drag-and-drop transfers into a single aggregate task card and replaces the header clear button with a highlighted green **DONE. Close** button once all tasks finish cleanly.
- **Predictable Child Window Stacking**: Keeps short-lived utility and settings windows (such as Error Logs, Settings, and Vault) above the main window while making long-running workspace windows (PING, Port Scanner, File Manager, Troy Disk Auditor, Editor, RDP/VNC, detached tabs) independent taskbar windows that can freely hide behind the main window and restore on re-click.
- **Explicit Script Approval in AI Assistant**: Adds an inline **Allow** button on the right side of AI Assistant commands blocked by the script/interpreter policy so users can explicitly approve running scripts when needed while keeping secret-protection checks and automatic-mode restrictions enforced.

### Bug Fixes
- **SSH Quick Menus (`Shift` / `Alt` Hold & Double-Tap)**: Restores Shift and Alt hold and double-tap quick menus in SSH terminals after the `egui 0.38.1` upgrade and filters standalone modifier keys from terminal input handling.

## 6.42.1-9.fc45

**New in QUASAR Terminal — Built-in Troy Disk Auditor:** an interactive sunburst disk-space analyzer and cross-protocol backup/cleanup tool for Local drives, SMB, SSH, SFTP, FTP/FTPS, and S3. **How to launch:** click the color **Troy Disk Auditor** icon on the toolbar in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.

### Highlights
- **[feat] Built-in Troy Disk Auditor (How to Launch)**: Analyze local and remote storage visually with an interactive sunburst map and perform cross-protocol Copy, zero-temp streaming ZIP64 Backup, verified Move, or Delete across Local, SMB, SSH, SFTP, FTP/FTPS, and S3 without leaving QUASAR. Open it from the color **Troy Disk Auditor** toolbar button in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.

### Interface
- **Reachability Dots for All Saved Connection Types**: Extends the left-side reachability indicator dot and background monitoring in the Saved Connections list to FTP/FTPS/SFTP, AWS S3, VNC, Telnet/TCP, SMB, and NFS alongside SSH and RDP.
- **File Type Column in SSH Explorer & File Manager**: Adds a resizable, sortable **Type** column before **Size** across SSH Explorer and both File Manager panes, displaying localized file types across all six languages.
- **Single Batch Transfer Task & Clear Completion Button**: Groups multi-file drag-and-drop transfers into a single aggregate task card and replaces the header clear button with a highlighted green **DONE. Close** button once all tasks finish cleanly.
- **Predictable Child Window Stacking**: Keeps short-lived utility and settings windows (such as Error Logs, Settings, and Vault) above the main window while making long-running workspace windows (PING, Port Scanner, File Manager, Troy Disk Auditor, Editor, RDP/VNC, detached tabs) independent taskbar windows that can freely hide behind the main window and restore on re-click.
- **Explicit Script Approval in AI Assistant**: Adds an inline **Allow** button on the right side of AI Assistant commands blocked by the script/interpreter policy so users can explicitly approve running scripts when needed while keeping secret-protection checks and automatic-mode restrictions enforced.

### Bug Fixes
- **SSH Quick Menus (`Shift` / `Alt` Hold & Double-Tap)**: Restores Shift and Alt hold and double-tap quick menus in SSH terminals after the `egui 0.38.1` upgrade and filters standalone modifier keys from terminal input handling.
- Synchronized with Windows `6.42.1.9` from the same source tree.

## 6.42.1.8

**New in QUASAR Terminal — Built-in Troy Disk Auditor:** an interactive sunburst disk-space analyzer and cross-protocol backup/cleanup tool for Local drives, SMB, SSH, SFTP, FTP/FTPS, and S3. **How to launch:** click the color **Troy Disk Auditor** icon on the toolbar in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.

### Highlights
- **[feat] Built-in Troy Disk Auditor (How to Launch)**: Analyze local and remote storage visually with an interactive sunburst map and perform cross-protocol Copy, zero-temp streaming ZIP64 Backup, verified Move, or Delete across Local, SMB, SSH, SFTP, FTP/FTPS, and S3 without leaving QUASAR. Open it from the color **Troy Disk Auditor** toolbar button in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.

### Interface
- **Color Troy Disk Auditor Toolbar Icon**: Replaces the monochrome Disk Auditor toolbar glyph with the full-color Troy application icon across all supported toolbars.
- **Backup Remote Directory Navigation**: Displays the current remote directory with one-click parent navigation (`↑`) at the top of the Troy Disk Auditor backup destination folder tree, honoring Streamer Mode masking and POSIX, Windows, and UNC paths.

### Improvements & Bug Fixes
- **Live SSH Session Scanning & Remote Protocol Stability**: Adds live SSH session scan pumping for Troy Disk Auditor and refines SSH/SFTP, FTP/FTPS, and local/SMB audit adapters, file panel integration, and FTP/SFTP profile handling.

## 6.42.1-8.fc45

**New in QUASAR Terminal — Built-in Troy Disk Auditor:** an interactive sunburst disk-space analyzer and cross-protocol backup/cleanup tool for Local drives, SMB, SSH, SFTP, FTP/FTPS, and S3. **How to launch:** click the color **Troy Disk Auditor** icon on the toolbar in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.

### Highlights
- **[feat] Built-in Troy Disk Auditor (How to Launch)**: Analyze local and remote storage visually with an interactive sunburst map and perform cross-protocol Copy, zero-temp streaming ZIP64 Backup, verified Move, or Delete across Local, SMB, SSH, SFTP, FTP/FTPS, and S3 without leaving QUASAR. Open it from the color **Troy Disk Auditor** toolbar button in the **Local Terminal**, **SSH Terminal / SSH Explorer**, **File Manager**, or **S3 Browser**.

### Interface
- **Color Troy Disk Auditor Toolbar Icon**: Replaces the monochrome Disk Auditor toolbar glyph with the full-color Troy application icon across all supported toolbars.
- **Backup Remote Directory Navigation**: Displays the current remote directory with one-click parent navigation (`↑`) at the top of the Troy Disk Auditor backup destination folder tree, honoring Streamer Mode masking and POSIX, Windows, and UNC paths.

### Improvements & Bug Fixes
- **Live SSH Session Scanning & Remote Protocol Stability**: Adds live SSH session scan pumping for Troy Disk Auditor and refines SSH/SFTP, FTP/FTPS, and local/SMB audit adapters, file panel integration, and FTP/SFTP profile handling.
- Synchronized with Windows `6.42.1.8` from the same source tree.

## 6.42.1.7

Fixes plain FTP connections when a server rejects Explicit FTPS, wires immediate secret-free connection logging into Error Logs across all connection types, fixes saving updated passwords to the encrypted Password Vault after authentication retries, and makes **As is** the default `Enter` action in the SSH clipboard paste confirmation dialog.

### Bug Fixes
- **Plain FTP Connection & Protocol-Aware Auth Prompts**: Fixes plain FTP connections looping on password prompts when a server rejects Explicit FTPS (`AUTH TLS`) with `530`, adds an explicit one-click **Connect without encryption (FTP)** retry option, and displays protocol-accurate **FTP/FTPS** or **SFTP** authentication dialog titles instead of **SSH**.
- **Immediate Connection & Error Diagnostics Logging**: Wires immediate, secret-free connection lifecycle and error logging into **Settings -> Data & Diagnostics -> Error Logs** across all connection types (SSH, SFTP, FTP/FTPS, S3, SMB, NFS, RDP, VNC, Telnet, Serial, and Troy Disk Auditor).
- **Password Vault Update After Auth Retry**: Fixes saving an updated password to the encrypted Password Vault after an authentication retry so subsequent launches automatically use the newly saved password instead of prompting again.

### Interface
- **SSH Clipboard Paste Default Action**: Makes **As is** the default `Enter` action in the SSH clipboard paste confirmation dialog.

## 6.42.1-7.fc45

Fedora 45 x86_64 (GNOME/Wayland) release synchronized with Windows `6.42.1.7`, fixing plain FTP connections when a server rejects Explicit FTPS, wiring immediate secret-free connection logging into Error Logs across all connection types, fixing Password Vault password updates after authentication retries, and making **As is** the default `Enter` action in the SSH clipboard paste confirmation dialog.

### Bug Fixes
- **Plain FTP Connection & Protocol-Aware Auth Prompts**: Fixes plain FTP connections looping on password prompts when a server rejects Explicit FTPS (`AUTH TLS`) with `530`, adds an explicit one-click **Connect without encryption (FTP)** retry option, and displays protocol-accurate **FTP/FTPS** or **SFTP** authentication dialog titles instead of **SSH**.
- **Immediate Connection & Error Diagnostics Logging**: Wires immediate, secret-free connection lifecycle and error logging into **Settings -> Data & Diagnostics -> Error Logs** across all connection types (SSH, SFTP, FTP/FTPS, S3, SMB, NFS, RDP, VNC, Telnet, Serial, and Troy Disk Auditor).
- **Password Vault Update After Auth Retry**: Fixes saving an updated password to the encrypted Password Vault after an authentication retry so subsequent launches automatically use the newly saved password instead of prompting again.

### Interface
- **SSH Clipboard Paste Default Action**: Makes **As is** the default `Enter` action in the SSH clipboard paste confirmation dialog.
- Synchronized with Windows `6.42.1.7` from the same source tree.

## 6.42.1.6

Fixes Troy Disk Auditor backup destination selection, remote-to-local backup validation, and UI freeze or close-hang issues, and names new backup archives and folders after the selected items.

### Bug Fixes
- **Troy Disk Auditor Backup Destination Dropdown**: Fixes backup destination connection dropdown behavior when running Troy Disk Auditor from SSH sessions.
- **Remote-to-Local Backup Path Validation**: Fixes false infinite-recursion validation errors on Linux when backing up remote SSH, SFTP, FTP/FTPS, or S3 folders to a local directory.
- **Non-Blocking UI & Clean Window Close**: Eliminates intermittent Troy Disk Auditor UI freezes and window close hangs by removing UI-thread network waits and detaching worker teardown on close.

### Interface
- **Descriptive Backup Naming**: Names Troy Disk Auditor backups after the selected file or folder (`<Name>_TroyBackup_<date>_<time>.zip`, or comma-separated names when under 100 characters, falling back to `TroyBackup_<date>_<time>.zip`).

## 6.42.1-6.fc45

Fedora 45 x86_64 (GNOME/Wayland) release synchronized with Windows `6.42.1.6`, fixing Troy Disk Auditor backup destination selection, remote-to-local backup validation, and UI freeze or close-hang issues, and naming new backup archives and folders after the selected items.

### Bug Fixes
- **Troy Disk Auditor Backup Destination Dropdown**: Fixes backup destination connection dropdown behavior when running Troy Disk Auditor from SSH sessions.
- **Remote-to-Local Backup Path Validation**: Fixes false infinite-recursion validation errors on Linux when backing up remote SSH, SFTP, FTP/FTPS, or S3 folders to a local directory.
- **Non-Blocking UI & Clean Window Close**: Eliminates intermittent Troy Disk Auditor UI freezes and window close hangs by removing UI-thread network waits and detaching worker teardown on close.

### Interface
- **Descriptive Backup Naming**: Names Troy Disk Auditor backups after the selected file or folder (`<Name>_TroyBackup_<date>_<time>.zip`, or comma-separated names when under 100 characters, falling back to `TroyBackup_<date>_<time>.zip`).
- Synchronized with Windows `6.42.1.6` from the same source tree.

## 6.42.1.5

Unifies the Appearance menu with the interactive first-launch setup wizard (including the live language-selection glyph swarm), removes the legacy Appearance window, restores exact Troy Disk Auditor sunburst legend layout and colors across all themes and DPI scales, and improves remote scanning performance and stability across SSH/SFTP, FTP/FTPS, S3, and SMB connections.

### Interface
- **Unified Appearance Setup Wizard**: Replaces the legacy Appearance window with the interactive first-launch setup wizard directly from the Appearance menu, bringing together language selection with the interactive glyph swarm and appearance customization in a single modern flow.
- **Troy Disk Auditor Sunburst Legend Parity**: Aligns the embedded sunburst map legend with the original Troy vertical layout and category colors across all themes and `75%–175%` DPI scales, with full 6-language localization for volume usage labels and context actions.

### Performance
- **Remote Connection Performance & Stability**: Improves scanning throughput, connection resilience, and error recovery across remote SSH/SFTP, FTP/FTPS, S3, and SMB targets in Troy Disk Auditor.

## 6.42.1-5.fc45

Fedora 45 x86_64 (GNOME/Wayland) release synchronized with Windows `6.42.1.5`, unifying the Appearance menu with the interactive first-launch setup wizard and live language-picker glyph swarm, restoring exact Troy Disk Auditor sunburst legend layout and colors, and improving remote scanning performance, startup reliability, credential handling, and POSIX path formatting across SSH/SFTP, FTP/FTPS, S3, and SMB connections across all six interface languages at 75%–175% scaling.

### Interface
- **Unified Appearance Setup Wizard & Interactive Glyph Swarm**: Replaces the legacy Appearance window with the interactive first-launch setup wizard directly from the Appearance menu, featuring a live glyph swarm that follows the cursor and orbits around hovered language cards.
- **Troy Disk Auditor Sunburst Legend Parity & Adaptive Layout**: Aligns the embedded sunburst map legend with the original Troy vertical layout and category colors across all themes and `75%–175%` DPI scales, shortens button and badge labels across all 6 interface languages (English, Russian, German, Spanish, French, and Simplified Chinese), and makes toolbars, scanning actions, the Collector dock, sidebar controls, the owner filter, and backup dialogs dynamically size and wrap cleanly without text clipping or layout distortion.

### Performance
- **Remote Connection Performance & Stability**: Improves scanning throughput, connection resilience, and error recovery across remote SSH/SFTP, FTP/FTPS, S3, and SMB targets in Troy Disk Auditor.

### Bug Fixes
- **Troy Disk Auditor SSH/SFTP Scan Startup**: Fixes Troy Disk Auditor failing to start SSH and SFTP scans from SSH Explorer by adding a hybrid native SSH2 and OpenSSH transport with saved and Password Vault credentials, key/passphrase, system SSH agent, `known_hosts`, and proxy support, safe remote path and home-directory resolution, and working **Rescan** recovery after scan errors.
- **Troy Disk Auditor FTP/FTPS Scan Startup & Proxy Routing**: Fixes authenticated FTP/FTPS scan startup from the File Manager, preserves Implicit FTPS (port 990), adds HTTP/SOCKS proxy routing, normalizes root and remote paths safely, and reports connection errors cleanly.
- **Troy Disk Auditor S3 & SMB Reliability**: Prevents cross-account S3 credential reuse, adds region-redirect handling for post-scan S3 actions, fixes bucket-prefix stripping, enables credentials for unmounted saved SMB backup targets, and fixes destination browser error caching.
- **Consistent Remote POSIX Path Formatting**: Ensures SSH, SFTP, FTP/FTPS, and S3 paths consistently use forward slashes (`/`) across scan paths, breadcrumbs, the sidebar, the Collector, Quick Preview, and backup dialogs.
- Synchronized with Windows `6.42.1.5` from the same source tree.

## 6.42.1.4

Replaces the static language-selection background grid with an interactive glyph swarm that tracks the cursor and orbits around hovered language cards.

### Interface
- **Interactive Language-Picker Glyph Swarm**: Replaces the static language-selection background grid with a live glyph swarm that follows the mouse cursor and clings to and orbits around the hovered language card.

## 6.42.1.3

Fixes remote POSIX path separator formatting in Troy Disk Auditor on Windows so SSH, SFTP, FTP/FTPS, and S3 paths consistently display forward slashes.

### Bug Fixes
- **Troy Disk Auditor Remote POSIX Path Formatting**: Fixes remote POSIX path formatting in Troy Disk Auditor on Windows so SSH, SFTP, FTP/FTPS, and S3 paths consistently use forward slashes (`/`) instead of mixed backslashes (`\`) across scan paths, breadcrumbs, the sidebar, the Collector, Quick Preview, and backup dialogs.

## 6.42.1-3.fc45

Fedora 45 x86_64 (GNOME/Wayland) release synchronized with Windows `6.42.1.3`, fixing Troy Disk Auditor remote scan startup, credential handling, and POSIX path formatting across SSH/SFTP, FTP/FTPS, S3, and SMB connections, and refining localized labels and responsive layout sizing across all six interface languages at 75%–175% scaling.

### Bug Fixes
- **Troy Disk Auditor SSH/SFTP Scan Startup**: Fixes Troy Disk Auditor failing to start SSH and SFTP scans from SSH Explorer by adding a hybrid native SSH2 and OpenSSH transport with saved and Password Vault credentials, key/passphrase, system SSH agent, `known_hosts`, and proxy support, safe remote path and home-directory resolution, and working **Rescan** recovery after scan errors.
- **Troy Disk Auditor FTP/FTPS Scan Startup & Proxy Routing**: Fixes authenticated FTP/FTPS scan startup from the File Manager, preserves Implicit FTPS (port 990), adds HTTP/SOCKS proxy routing, normalizes root and remote paths safely, and reports connection errors cleanly.
- **Troy Disk Auditor S3 & SMB Reliability**: Prevents cross-account S3 credential reuse, adds region-redirect handling for post-scan S3 actions, fixes bucket-prefix stripping, enables credentials for unmounted saved SMB backup targets, and fixes destination browser error caching.
- **Consistent Remote POSIX Path Formatting**: Ensures SSH, SFTP, FTP/FTPS, and S3 paths consistently use forward slashes (`/`) across scan paths, breadcrumbs, the sidebar, the Collector, Quick Preview, and backup dialogs.

### Interface
- **Crisp Localized Labels & Adaptive Layout**: Shortens Troy Disk Auditor button and badge labels across all 6 interface languages (English, Russian, German, Spanish, French, and Simplified Chinese) and makes toolbars, scanning actions, the Collector dock, sidebar controls, the owner filter, and backup dialogs dynamically size and wrap cleanly at `75%–175%` scaling without text clipping or layout distortion.
- Synchronized with Windows `6.42.1.3` from the same source tree.

## 6.42.1.2

Fixes Troy Disk Auditor remote scan startup and credential handling across SSH/SFTP, FTP/FTPS, S3, and SMB connections, and refines localized labels and responsive layout sizing across all six interface languages at 75%–175% scaling.

### Bug Fixes
- **Troy Disk Auditor SSH/SFTP Scan Startup**: Fixes Troy Disk Auditor failing to start SSH and SFTP scans from SSH Explorer by adding a hybrid native SSH2 and OpenSSH transport with saved and Password Vault credentials, key/passphrase, system SSH agent, `known_hosts`, and proxy support, safe remote path and home-directory resolution, and working **Rescan** recovery after scan errors.
- **Troy Disk Auditor FTP/FTPS Scan Startup & Proxy Routing**: Fixes authenticated FTP/FTPS scan startup from the File Manager, preserves Implicit FTPS (port 990), adds HTTP/SOCKS proxy routing, normalizes root and remote paths safely, and reports connection errors cleanly.
- **Troy Disk Auditor S3 & SMB Reliability**: Prevents cross-account S3 credential reuse, adds region-redirect handling for post-scan S3 actions, fixes bucket-prefix stripping, enables credentials for unmounted saved SMB backup targets, and fixes destination browser error caching.

### Interface
- **Crisp Localized Labels & Adaptive Layout**: Shortens Troy Disk Auditor button and badge labels across all 6 interface languages (English, Russian, German, Spanish, French, and Simplified Chinese) and makes toolbars, scanning actions, the Collector dock, sidebar controls, the owner filter, and backup dialogs dynamically size and wrap cleanly at `75%–175%` scaling without text clipping or layout distortion.

## 6.42.1.1

Integrates the Troy Disk Auditor native subwindow across Local, SMB/UNC, SSH, SFTP, FTP/FTPS, and S3 workspaces with cross-protocol streaming transfers and saved-connection destination selection, upgrades the UI framework to `egui`/`eframe 0.38.1`, and fixes secondary-viewport accessibility initialization.

### New Features
- **Integrated Troy Disk Auditor Subwindow**: Launches a shared native disk-auditor window directly from four toolbars — Local Terminal, SSH Terminal & SSH Explorer, File Manager (active panel), and S3 Browser — analyzing the active directory or bucket prefix with interactive sunburst visualization, Collector staging, 16 KiB Quick Preview, live "Stop & Show Collected", and one-click reveal back into QUASAR panels.
- **Six-Protocol Native & Adaptive Scanning**: Supports Local drives and SMB/UNC shares (network-aware concurrency, `FileId == 0` deduplication guard, deferred owner indexing, active share-lease reuse), three-tier adaptive SSH streaming (`exec` NUL stream with stall watchdog, inline Python/POSIX fallbacks, and automatic SFTP fallback), pipelined binary SFTP v3 BFS (`statvfs` capacity probe), adaptive FTP/FTPS (`FEAT`, `MLSD` with `CWD` and `LIST` fallbacks, shared TLS session resumption, `421`/`530` concurrency backoff), and parallel S3 `ListObjectsV2` scanning with throttle backoff, region redirects, and archival storage-class tagging.
- **Cross-Protocol Copy, Zero-Temp-Disk ZIP64, Verified Move & Orbital Fuse Delete**: Transfers collected items directly between any pair of supported endpoints using native server-side fast paths when source and target share an endpoint (`CopyFileExW`, `cp -a`/`mv`, `posix-rename`, `RNFR`/`RNTO`, `CopyObject`/`UploadPartCopy`), bounded streaming ring buffers and non-seeking `StreamingZipWriter` ZIP64 archives without local temporary files, post-commit target verification before removing Move sources, and a 10-second Orbital Fuse confirmation for destructive cleanup while keeping active tasks running across source switches.
- **Non-Blocking Saved-Connection Destination Picker**: Selects local folders or saved QUASAR SSH, SFTP, FTP/FTPS, S3, and SMB profiles as backup or move destinations directly inside the auditor, reusing active sessions and unlocked Password Vault credentials or prompting for ephemeral in-memory credentials without blocking the UI thread during remote directory browsing.

### Interface
- **Full 6-Language Localization & Theme Harmony**: Localizes all embedded disk-auditor controls, tooltips, dialogs, and sunburst hover readouts across English, Russian, German, Spanish, French, and Simplified Chinese (`75%–175%` DPI), aligns window chrome with QUASAR's dark theme while preserving sunburst category colors, and adds a close confirmation guard whenever background transfers are in progress.

### Performance
- **UI Framework Upgrade (`egui`/`eframe 0.38.1`)**: Upgrades the entire workspace rendering and windowing stack to `egui`/`eframe`/`egui-winit 0.38.1` and `wgpu 30.0.2` (supporting both `wgpu` and `glow` backends) for smoother rendering and up-to-date graphics pipeline compatibility.

### Security
- **Policy, Streamer Mode & Protected-Root Enforcement**: Enforces Enterprise Policy protocol restrictions and `hide_disabled_ui` across all four launch toolbars and the Destination Picker, masks hostnames, bucket names, and paths in Streamer Mode, keeps ephemeral credentials strictly in zeroized memory, and blocks deletion of OS system directories, 14 POSIX system roots, FTP root `/`, SMB share roots, and S3 bucket roots.

### Bug Fixes
- **Secondary-Viewport Accessibility Initialization**: Creates secondary native windows hidden until the accessibility adapter (`accesskit_winit`) finishes initialization before showing them, preventing startup panics when opening owned tool or settings windows.

## 6.42.0.1

Introduces opt-in four-level AI agent UI control over local MCP, CLI, AccessKit, and redacted Set-of-Mark screenshots, adds a unified Settings AI submenu with a self-contained guide, refines active-tab and SSH frame visuals, and fixes Settings submenu freezes, multibyte Ctrl shortcut crashes, and SSH Ctrl+C and arrow-key reliability.

### New Features
- **Four-Level AI Agent Control (MCP, CLI & IPC)**: Adds opt-in, fail-closed external agent control via `quasar-terminal mcp` (stdio JSON-RPC 2.0 server with 23 tools and 4 resources) and `quasar-terminal ctl` (14 subcommands) over owner-only local authenticated IPC with dual-clock replay protection, live active-client tracking, token revocation, and per-session rate limiting.
- **Native Accessibility & Redacted Set-of-Mark Screenshots**: Publishes locale-independent `automation_id` controls via AccessKit to Windows UI Automation across all 6 interface languages, supports `OSC 133` command block inspection and prompt-wait synchronization, and provides on-demand `ui_screenshot` with Set-of-Mark (`[1]..[N]`) annotations for RDP/VNC canvases while opaquely redacting secret fields.
- **Built-in AI UI Actions & Direct Remote File Open**: Allows the optional SSH AI Assistant to propose policy-validated UI actions — including opening a remote file directly into the built-in editor (read/open only, manual save), opening SSH Explorer at a path, managing split layouts, focusing tabs, and launching safe diagnostic tools — each gated by explicit user confirmation.
- **Unified Settings AI Submenu & Self-Contained Guide**: Consolidates **AI · provider and model**, **External Agent Control**, and **AI Agent Guide** under **Settings -> AI**, with a complete in-app guide (`settings.ai_agent_guide`), `quasar-terminal mcp --guide`, `quasar://guide/quickstart`, and bundled `AI-AGENT-GUIDE.md` & `llms.txt` documentation verified across the standalone installer and in-app updater.

### Interface
- **Light-Green Active Tab & SSH Frame Identity**: Applies a subtle light-green fill across the entire active workspace tab while preserving split, activity, and environment borders, and displays the SSH connection's group, name, and IP address on the top-right terminal frame border (with streamer-mode masking and clean truncation on narrow split panes).
- **Dynamic Installer Sidebar & Denser Quasar Jets**: Replaces the static Windows installer sidebar artwork with a real-time animated quasar and digital-rain scene, and adds denser, balanced polar jet streams with layered additive beams to both the welcome screen quasar and the installer sidebar.

### Security
- **Strict Vault, Auth & Confirmation Isolation**: Excludes Password Vault and authentication challenge windows (including inline SFTP authentication prompts) from UI tree inspection, automation, and screenshots, blocks automated clicks on protected confirmation modals, enforces read-only mode by default, and routes `[PROD]` or high-risk commands through explicit user confirmation.

### Bug Fixes
- **Settings Submenu Click Freeze**: Fixes an indefinite UI freeze when clicking second-block Settings submenu headers (**Security and access**, **Network and protocols**, **Terminal tools**, **Data and diagnostics**, and **AI**) caused by re-entering `egui::Context` locks inside a `data_mut` closure, and removes nested viewport-ID read locks inside `Context::data` closures.
- **Terminal Ctrl Shortcut Crash on Multibyte UTF-8 Rows**: Fixes a UTF-8 character-boundary crash in plain-text URL detection (`plain_urls_in_text`) triggered when holding `Ctrl` (for example during `Ctrl+X` or `Ctrl+Q` in local or remote editors) while hovering over terminal lines containing multibyte characters.
- **SSH Ctrl+C Stability & Arrow-Key Reliability**: Hardens terminal selection and `vt100` / BiDi cell bounds against resize-induced crashes on `Ctrl+C`, installs a Windows console control guard (`SetConsoleCtrlHandler`) so console control events never terminate the GUI window, upgrades plain `/bin/sh` / `dash` SSH login bootstrap to interactive `bash` when available, clears stale application-cursor (`DECCKM`) mode on prompt return, and resets stuck keyboard modifiers on window focus loss so arrow keys do not print literal escape sequences.
- **Accessibility Focus Hardening**: Sanitizes accessibility tree updates whose focus target is absent from the current frame's node list.
- Synchronized with Fedora `6.42.0-1.fc45` from the same source tree.

## 6.42.0-1.fc45

Brings opt-in four-level AI agent UI control over local MCP, CLI, AT-SPI2, and redacted Set-of-Mark screenshots to Fedora 45 (GNOME/Wayland), adds a unified Settings AI submenu with a self-contained guide, refines active-tab and SSH frame visuals, and fixes Settings submenu freezes, multibyte Ctrl shortcut crashes, SSH Ctrl+C and arrow-key reliability, and Wayland layout-probe stability.

### New Features
- **Four-Level AI Agent Control (MCP, CLI & IPC)**: Adds opt-in, fail-closed external agent control via `quasar-terminal mcp` (stdio JSON-RPC 2.0 server with 23 tools and 4 resources) and `quasar-terminal ctl` (14 subcommands) over an owner-only Unix domain socket (`SO_PEERCRED`) with dual-clock replay protection, live active-client tracking, token revocation, and per-session rate limiting.
- **Native Accessibility & Redacted Set-of-Mark Screenshots**: Publishes locale-independent `automation_id` controls via AccessKit to Linux AT-SPI2 across all 6 interface languages, supports `OSC 133` command block inspection and prompt-wait synchronization, and provides on-demand `ui_screenshot` with Set-of-Mark (`[1]..[N]`) annotations for RDP/VNC canvases while opaquely redacting secret fields.
- **Built-in AI UI Actions & Direct Remote File Open**: Allows the optional SSH AI Assistant to propose policy-validated UI actions — including opening a remote file directly into the built-in editor (read/open only, manual save), opening SSH Explorer at a path, managing split layouts, focusing tabs, and launching safe diagnostic tools — each gated by explicit user confirmation.
- **Unified Settings AI Submenu & Self-Contained Guide**: Consolidates **AI · provider and model**, **External Agent Control**, and **AI Agent Guide** under **Settings -> AI**, installs `AI-AGENT-GUIDE.md` and `llms.txt` under `%{_docdir}/quasar-terminal/`, and exposes `quasar-terminal mcp --guide` and `quasar://guide/quickstart`.

### Interface
- **Light-Green Active Tab & SSH Frame Identity**: Applies a subtle light-green fill across the entire active workspace tab while preserving split, activity, and environment borders, and displays the SSH connection's group, name, and IP address on the top-right terminal frame border (with streamer-mode masking and clean truncation on narrow split panes).
- **Denser Quasar Polar Jet Streams**: Increases polar jet particle density, balances both poles evenly, tightens the jet cone, and adds layered additive amber/white-gold jet beams on the welcome screen quasar.

### Security
- **Strict Vault, Auth & Confirmation Isolation**: Excludes Password Vault and authentication challenge windows (including inline SFTP authentication prompts) from UI tree inspection, automation, and screenshots, blocks automated clicks on protected confirmation modals, enforces read-only mode by default, and routes `[PROD]` or high-risk commands through explicit user confirmation.

### Bug Fixes
- **Settings Submenu Click Freeze**: Fixes an indefinite UI freeze when clicking second-block Settings submenu headers (**Security and access**, **Network and protocols**, **Terminal tools**, **Data and diagnostics**, and **AI**) caused by re-entering `egui::Context` locks inside a `data_mut` closure, and removes nested viewport-ID read locks inside `Context::data` closures.
- **Terminal Ctrl Shortcut Crash on Multibyte UTF-8 Rows**: Fixes a UTF-8 character-boundary crash in plain-text URL detection (`plain_urls_in_text`) triggered when holding `Ctrl` (for example during `Ctrl+X` or `Ctrl+Q` in local or remote editors) while hovering over terminal lines containing multibyte characters.
- **SSH Ctrl+C Stability & Arrow-Key Reliability**: Hardens terminal selection and `vt100` / BiDi cell bounds against resize-induced crashes on `Ctrl+C`, upgrades plain `/bin/sh` / `dash` SSH login bootstrap to interactive `bash` when available, clears stale application-cursor (`DECCKM`) mode on prompt return, and resets stuck keyboard modifiers on window focus loss so arrow keys do not print literal escape sequences.
- **Wayland Layout Probe & Accessibility Focus Hardening**: Skips background X11 keyboard-layout probing in Wayland sessions unless X11 is explicitly requested, initializes `libX11` thread safety once on X11 sessions, and sanitizes accessibility tree updates whose focus target is absent from the current frame's node list.
- Synchronized with Windows `6.42.0.1` from the same source tree.

## 6.41.1.6

Local Windows x64 stability update fixing an indefinite UI freeze when clicking Settings submenu headers, fixing a UTF-8 crash triggered when holding Ctrl over multibyte terminal output, and hardening Wayland keyboard-layout probing and accessibility focus updates.

### Bug Fixes
- **Settings Submenu Click Freeze**: Fixes a UI-thread self-deadlock when clicking second-block Settings submenu headers (such as **Security and access**, **Network and protocols**, **Terminal tools**, **Data and diagnostics**, and **AI**) caused by re-entering `egui::Context` locks inside a `data_mut` closure, and removes nested viewport-ID read locks inside `Context::data` closures.
- **Terminal Ctrl Shortcut Crash on Multibyte UTF-8 Rows**: Fixes a UTF-8 character-boundary panic in plain-text URL detection (`plain_urls_in_text`) triggered when holding `Ctrl` (for example during `Ctrl+X` or `Ctrl+Q` in local or remote sessions) while the pointer hovers over a terminal row containing multibyte UTF-8 characters.
- **Wayland Layout Probe & Accessibility Focus Hardening**: Skips background X11 keyboard-layout probing in Wayland sessions unless X11 is explicitly requested, loads `libX11` once with thread initialization on X11 sessions, and sanitizes accessibility tree updates whose focus target is absent from the current frame's node list.

## 6.41.1.5

Local Windows x64 stability update hardening SSH Ctrl+C handling against unexpected crashes or console exits and fixing arrow-key escape sequences printed as literal characters in SSH prompts.

### Bug Fixes
- **SSH Ctrl+C Stability & Console Exit Guard**: Hardens terminal selection extraction and `vt100` / BiDi cell bounds against panics or column underflows when pressing Ctrl+C after terminal resizes, and installs a Windows console control handler (`SetConsoleCtrlHandler`) so `CTRL_C_EVENT` / `CTRL_BREAK_EVENT` never terminates the GUI window.
- **SSH Arrow-Key Input Reliability**: Upgrades plain `/bin/sh` / `dash` SSH login bootstrap to interactive `bash` when available on the host, clears stale application-cursor (`DECCKM`) mode when returning to the primary shell prompt (`OSC 133;A` / prompt hook), and resets stuck keyboard modifiers on window focus loss so plain arrow keys do not print literal escape sequences into the command line.

## 6.41.1.4

Local Windows x64 update refining active tab highlighting, unifying AI settings under a dedicated **AI** submenu with a self-contained path-free AI guide, and showing the connection group, name, and IP on the top-right SSH window frame.

### Interface
- **Light-Green Active Tab Background**: Applies a subtle light-green background fill across the entire active workspace tab while preserving split, activity, and environment borders.
- **Unified Settings -> AI Submenu**: Consolidates **AI · provider and model**, **External Agent Control**, and **AI Agent Guide** under a dedicated **AI** submenu in Settings.
- **Self-Contained Path-Free AI Agent Guide**: Expands the in-app AI Agent Guide (`settings.ai_agent_guide`), `quasar-terminal mcp --guide`, and `quasar://guide/quickstart` into a complete technical reference without hardcoded installation or file paths.
- **SSH Top-Right Frame Identity**: Displays the SSH connection's group, name, and IP address on the top-right frame border above the terminal canvas (with streamer-mode masking and clean truncation on narrow split panes).

## 6.41.1-4.fc45

Local Fedora 45 x86_64 (GNOME/Wayland) RPM build of `6.41.1` synchronized with Windows `6.41.1.4`, refining active tab highlighting, unifying AI settings under a dedicated **AI** submenu with a self-contained path-free AI guide, and displaying the connection group, name, and IP on the top-right SSH window frame.

### Interface & Packaging
- **Light-Green Active Tab Background**: Applies a subtle light-green background fill across the entire active workspace tab while preserving split, activity, and environment borders.
- **Unified Settings -> AI Submenu**: Consolidates **AI · provider and model**, **External Agent Control**, and **AI Agent Guide** under a dedicated **AI** submenu in Settings.
- **Self-Contained Path-Free AI Agent Guide**: Expands the in-app AI Agent Guide (`settings.ai_agent_guide`), `quasar-terminal mcp --guide`, and `quasar://guide/quickstart` into a complete technical reference without hardcoded installation or file paths.
- **SSH Top-Right Frame Identity**: Displays the SSH connection's group, name, and IP address on the top-right frame border above the terminal canvas (with streamer-mode masking and clean truncation on narrow split panes).
- **Byte-Identical Source Parity & GNOME Wayland QA**: Built from the exact same frozen source tree as Windows `6.41.1.4` and verified on live GNOME/Wayland.

## 6.41.1.3

Full verified build of `6.41.1` with four-level AI UI control (MCP/CLI/IPC, AccessKit/UI Automation, Set-of-Mark redacted screenshots, built-in AI `ui_action` with direct remote file open), top-level Settings AI Agent Guide (`setting_ai_agent_guide`), inline SFTP auth protection, bundled `AI-AGENT-GUIDE.md` & `llms.txt` validated across the standalone installer and in-app updater, and dynamic quasar/installer sidebar visuals.

### Bug Fixes & Packaging
- **Installer & Auto-Updater Documentation Allowlist**: Added `AI-AGENT-GUIDE.md` and `llms.txt` to the strict package-path allowlists of both the standalone Windows installer (`quasar-setup`) and in-app updater (`app_update.ps1`), verified end-to-end with silent installation and full offline AI coverage evidence (`11,696` routes).
- Synchronized with Fedora `6.41.1-3.fc45` from the same frozen source tree.

## 6.41.1-3.fc45

Full verified Fedora 45 x86_64 (GNOME/Wayland) RPM build of `6.41.1` synchronized with Windows `6.41.1.3`, featuring four-level AI UI control (MCP/CLI/Unix-socket IPC, AccessKit/AT-SPI2, Set-of-Mark redacted screenshots, built-in AI `ui_action` with direct remote file open), top-level Settings AI Agent Guide (`setting_ai_agent_guide`), inline SFTP auth protection, bundled `AI-AGENT-GUIDE.md` & `llms.txt`, and denser welcome-screen quasar polar jet streams.

### Verification & Packaging
- **Byte-Identical Source Parity & GNOME Wayland QA**: Built from the exact same frozen source snapshot as Windows `6.41.1.3`, with `AI-AGENT-GUIDE.md` and `llms.txt` installed under `%{_docdir}/quasar-terminal/` and verified on live GNOME/Wayland.

## 6.41.1.2

Full verified build of `6.41.1` with offline AI coverage evidence, four-level AI UI control (MCP/CLI/IPC, AccessKit/UI Automation, Set-of-Mark redacted screenshots, built-in AI `ui_action` with direct remote file open), inline SFTP auth protection, bundled `AI-AGENT-GUIDE.md`, and dynamic quasar/installer sidebar visuals.

### Verification & Packaging
- **Full Offline Verification Evidence**: Built with complete offline AI catalog coverage evidence (`11,696` routes), full `ui_dialogs` / `app_update` / negative verifier checks, and verified standalone installer + portable archive.
- **Top-Level Settings AI Agent Guide & Published Agent Docs**: Adds a dedicated top-level **AI Agent Guide** menu item (`setting_ai_agent_guide`, `SafeRead`) in Settings opening a full scrollable guide window (`settings.ai_agent_guide`) with direct AccessKit/`ui_tree` content exposure, plus bundled `AI-AGENT-GUIDE.md`, `llms.txt`, and `docs/AI-AGENT-CONTROL.md` alongside `quasar-terminal mcp --guide` and `quasar://guide/quickstart`.
- Synchronized with Fedora `6.41.1-2.fc45` from the same frozen source tree.

## 6.41.1-2.fc45

Full verified Fedora 45 x86_64 (GNOME/Wayland) RPM build of `6.41.1` with four-level AI UI control (MCP/CLI/Unix-socket IPC, AccessKit/AT-SPI2, Set-of-Mark redacted screenshots, built-in AI `ui_action` with direct remote file open), inline SFTP auth protection, top-level Settings AI Agent Guide window, bundled `AI-AGENT-GUIDE.md` and `llms.txt`, and denser welcome-screen quasar polar jet streams.

### Verification & Packaging
- **Top-Level Settings AI Agent Guide & Bundled Docs**: Adds the top-level **AI Agent Guide** menu item (`setting_ai_agent_guide`, `SafeRead`) and installs `AI-AGENT-GUIDE.md` and `llms.txt` under `%{_docdir}/quasar-terminal/` alongside `quasar-terminal mcp --guide` and `quasar://guide/quickstart`.
- **Byte-Identical Source Parity & GNOME Wayland QA**: Built from the same frozen source snapshot as Windows `6.41.1.2` and verified on live GNOME/Wayland.

## 6.41.1.1

Introduces four-level AI UI control over local authenticated IPC, standard Model Context Protocol (MCP) and CLI entrypoints, native accessibility trees via AccessKit and platform UI Automation, Set-of-Mark redacted screenshots, built-in AI Assistant UI actions with direct remote file opening, an embedded AI Agent Quickstart Guide, and updated animated quasar visuals.

### Interface
- **Dynamic Quasar & Matrix Windows Installer Sidebar**: Replaces the static Windows installer sidebar artwork with a real-time animated scene combining the main application's orange-gold glyph quasar and emerald Matrix digital rain, and removes the center application icon overlay.
- **Denser Quasar Polar Jet Streams**: Increases polar jet particle density, balances both poles evenly, tightens the jet cone, and adds layered additive amber/white-gold jet beams on both the main welcome screen quasar and the Windows installer sidebar.

### New Features
- **Four-Level AI UI Control Architecture**: Adds structured workspace and terminal control (Level 1), native accessibility tree exposure via AccessKit and UI Automation (Level 2), Set-of-Mark redacted visual inspection for graphical canvases (Level 3), and built-in AI Assistant UI action proposals with explicit user confirmation (Level 4).
- **Local MCP Server, CLI & Authenticated IPC**: Adds `quasar-terminal mcp` (stdio JSON-RPC 2.0 server exposing 23 tools and structured resources) and `quasar-terminal ctl` over a local owner-only authenticated IPC transport with dual-clock replay protection, live active-client tracking, token revocation, and per-session rate limiting.
- **Native Accessibility & Set-of-Mark Redacted Screenshots**: Publishes locale-independent automation IDs across all 6 interface languages, supports OSC 133 command block inspection and prompt-wait synchronization, and provides `ui_screenshot` with Set-of-Mark (`[1]..[N]`) annotations for RDP/VNC and visual verification while redacting secret controls and excluding sensitive windows.
- **Built-in AI `ui_action` & Direct Remote File Open**: Allows the built-in SSH AI Assistant to propose safe, policy-validated UI actions — including opening a remote file directly in the built-in editor (read/open only, manual save), opening the SSH file explorer at a path, adjusting split layouts, focusing tabs, and launching safe diagnostic tools — each gated by explicit confirmation.
- **AI Agent Quickstart Guide**: Bundles `AI-AGENT-GUIDE.md` in release packages and exposes it via `quasar-terminal mcp --guide` and the `quasar://guide/quickstart` MCP resource.

### Security
- **Strict Secret & Confirmation Isolation**: Excludes Password Vault and authentication challenge windows (including inline SFTP authentication prompts) from UI tree inspection, automation, and screenshots, blocks automated clicks on protected confirmation modals, enforces read-only mode when enabled, and routes `[PROD]` or high-risk commands through explicit user confirmation.
- Synchronized with Fedora `6.41.1-1.fc45` from the same source tree.

## 6.41.1-1.fc45

Brings four-level AI UI control over local authenticated Unix-socket IPC, standard Model Context Protocol (MCP) and CLI entrypoints, native accessibility trees via AccessKit and AT-SPI2, Set-of-Mark redacted screenshots, built-in AI Assistant UI actions with direct remote file opening, the bundled AI Agent Quickstart Guide, and denser welcome-screen quasar polar jet streams to Fedora 45 x86_64 (GNOME/Wayland).

### Interface
- **Denser Quasar Polar Jet Streams**: Increases polar jet particle density, balances both poles evenly, tightens the jet cone, and adds layered additive amber/white-gold jet beams on the main welcome screen quasar.

### New Features
- **Four-Level AI UI Control Architecture**: Adds structured workspace and terminal control (Level 1), native accessibility tree exposure via AccessKit and AT-SPI2 (Level 2), Set-of-Mark redacted visual inspection for graphical canvases (Level 3), and built-in AI Assistant UI action proposals with explicit user confirmation (Level 4).
- **Local MCP Server, CLI & Authenticated IPC**: Adds `quasar-terminal mcp` (stdio JSON-RPC 2.0 server exposing 23 tools and structured resources) and `quasar-terminal ctl` over an owner-only Unix domain socket (`SO_PEERCRED`) with dual-clock replay protection, live active-client tracking, token revocation, and per-session rate limiting.
- **Native Accessibility & Set-of-Mark Redacted Screenshots**: Publishes locale-independent automation IDs across all 6 interface languages, supports OSC 133 command block inspection and prompt-wait synchronization, and provides `ui_screenshot` with Set-of-Mark (`[1]..[N]`) annotations for RDP/VNC and visual verification while redacting secret controls and excluding sensitive windows.
- **Built-in AI `ui_action` & Direct Remote File Open**: Allows the built-in SSH AI Assistant to propose safe, policy-validated UI actions — including opening a remote file directly in the built-in editor (read/open only, manual save), opening the SSH file explorer at a path, adjusting split layouts, focusing tabs, and launching safe diagnostic tools — each gated by explicit confirmation.
- **AI Agent Quickstart Guide**: Installs `AI-AGENT-GUIDE.md` under `%{_docdir}/quasar-terminal/AI-AGENT-GUIDE.md` and exposes it via `quasar-terminal mcp --guide` and the `quasar://guide/quickstart` MCP resource.

### Security
- **Strict Secret & Confirmation Isolation**: Excludes Password Vault and authentication challenge windows (including inline SFTP authentication prompts) from UI tree inspection, automation, and screenshots, blocks automated clicks on protected confirmation modals, enforces read-only mode when enabled, and routes `[PROD]` or high-risk commands through explicit user confirmation.
- Synchronized with Windows `6.41.1.1` from the same source tree.

## 6.41.0.1

Introduces interactive schematic split layouts with drag-and-drop and pinned-tab persistence, adds native PIV smart card SSH authentication over PC/SC with touch confirmation, adds an SSH agent priority option with automatic system agent fallback, unifies neutral terminology across all six languages, and includes seven stability fixes.

### Interface
- **Interactive Schematic Split Layouts**: Long-pressing any terminal tab or choosing **Split screen** from its context menu opens a schematic popup of 6 split layouts (`50/50`, `65/35`, top/bottom, `1+2`, `2+1`, and `2×2`) with hover highlighting; once a split is active, long-pressing another tab opens a direct sector picker, tabs can be dragged and dropped directly into green-highlighted sectors, active split tabs carry a bright green outline, a dedicated **Reset split** icon appears before the tab strip (and in the tab context menu), and pinned tabs restore their exact split layout, divider ratios, and sector positions across restarts.
- **Neutral Standards-Based UI Terminology**: Standardizes interface labels, tooltips, and documentation across all 6 languages to describe features by open standards and file formats (`PIV`, `PC/SC`, system SSH agent, `.ppk`, `XLSX`, `Syslog / CLI`).

### New Features
- **Native PIV Smart Card SSH Over PC/SC**: Adds direct PC/SC (`winscard.dll`) smart card authentication for SSH connections supporting RSA-2048/3072/4096, ECDSA P-256/P-384, and Ed25519 keys, configurable PIV slot selection (`Auto`, `9A`, `9C`, `9D`, `9E`), two-factor authentication chains, and automatic fallback to other methods.
- **Interactive Hardware Touch Prompt**: Displays a dark touch confirmation card only after the SSH server accepts the smart card public key (`PK_OK`), with a **Cancel** action that immediately aborts the pending PC/SC operation across all 6 interface languages.
- **Prefer SSH Agent First & Agent Fallback**: Adds a **Prefer SSH agent first** toggle in SSH connection settings so system SSH agent keys can be tried before configured key files and passwords, and automatically falls back across available local SSH agents on Windows when the default agent pipe is unavailable or holds no matching keys.

### Security
- **Vault-Isolated Smart Card PIN Handling**: Keeps smart card PIN prompts strictly isolated from the Password Vault (never auto-filled or persisted), zeroes PIN and APDU buffers in memory immediately after use, and locks and resets smart card transactions upon completion or cancellation.

### Bug Fixes
- **Terminal, SSH, SMB, Picker & AI Stability**: Fixes a terminal paste-preview deadlock, a multi-byte UTF-8 slicing panic in SMB addresses, TCP half-close propagation on SSH port forwards after remote EOF, `Escape` handling in the saved-connections filter and during file-picker replace confirmations, a 64-entry cap on file-picker back history, and omission of `task_goal` payloads in chat-only SSH AI Assistant sessions.
- Synchronized with Fedora `6.41.0-1.fc45` from the same source tree.

## 6.41.0-1.fc45

Brings interactive schematic split layouts with drag-and-drop and pinned-tab persistence, the `Prefer SSH agent first` profile option, neutral standards-based terminology across all six languages, and seven stability fixes to Fedora 45 x86_64 (GNOME/Wayland).

### Interface
- **Interactive Schematic Split Layouts**: Long-pressing any terminal tab or choosing **Split screen** from its context menu opens a schematic popup of 6 split layouts (`50/50`, `65/35`, top/bottom, `1+2`, `2+1`, and `2×2`) with hover highlighting; once a split is active, long-pressing another tab opens a direct sector picker, tabs can be dragged and dropped directly into green-highlighted sectors, active split tabs carry a bright green outline, a dedicated **Reset split** icon appears before the tab strip (and in the tab context menu), and pinned tabs restore their exact split layout, divider ratios, and sector positions across restarts.
- **Neutral Standards-Based UI Terminology**: Standardizes interface labels, tooltips, and documentation across all 6 languages to describe features by open standards and file formats (`PIV`, `PC/SC`, system SSH agent, `.ppk`, `XLSX`, `Syslog / CLI`).

### New Features
- **Prefer SSH Agent First Profile Option**: Adds a **Prefer SSH agent first** toggle in SSH connection settings so keys from the system SSH agent can be tried before configured key files and passwords, with automatic fallback to standard profile authentication.

### Bug Fixes
- **Terminal, SSH, SMB, Picker & AI Stability**: Fixes a terminal paste-preview deadlock, a multi-byte UTF-8 slicing panic in SMB addresses, TCP half-close propagation on SSH port forwards after remote EOF, `Escape` handling in the saved-connections filter and during file-picker replace confirmations, a 64-entry cap on file-picker back history, and omission of `task_goal` payloads in chat-only SSH AI Assistant sessions.
- Synchronized with Windows `6.41.0.1` from the same source tree.

## 6.40.1.6

Adds native Windows PIV smart card SSH authentication over PC/SC with touch confirmation and slot selection, adds an SSH profile option to prefer SSH agents first, and fixes Windows system SSH agent fallback.

### New Features
- **Native Windows PIV Smart Card SSH**: Adds direct PC/SC (`winscard.dll`) smart card authentication for SSH connections supporting RSA-2048/3072/4096, ECDSA P-256/P-384, and Ed25519 keys, configurable PIV slot selection (`Auto`, `9A`, `9C`, `9D`, `9E`), two-factor authentication chains, and automatic fallback to other methods.
- **Interactive Hardware Touch Prompt**: Displays a dark touch confirmation card only after the SSH server accepts the smart card public key, with a **Cancel** action that immediately aborts the pending PC/SC operation across all 6 interface languages.
- **Prefer SSH Agent First Profile Option**: Adds a **Prefer SSH agent first** toggle in SSH connection settings so agent keys can be tried before other configured credentials.

### Security
- **Vault-Isolated Smart Card PIN Handling**: Keeps smart card PIN prompts strictly isolated from the Password Vault (never auto-filled or persisted), clears PIN and APDU buffers in memory immediately after use, and locks and resets smart card transactions upon completion or cancellation.

### Bug Fixes
- **Windows System SSH Agent Fallback**: Fixed SSH and Run-on-Hosts authentication on Windows to fall back cleanly to an available local SSH agent when the Windows OpenSSH Agent named pipe is unavailable or holds no matching keys.

## 6.40.1.5

Stability and bug-fix release resolving seven reliability issues across terminal paste preview, SMB address handling, SSH port forwarding, saved connections, the file picker, and the SSH AI Assistant.

### Bug Fixes
- **Terminal Paste Preview Deadlock**: Fixed a deadlock that could occur when opening or resolving the terminal paste preview.
- **SMB Address UTF-8 Slicing Panic**: Fixed a panic when slicing SMB addresses containing multi-byte UTF-8 characters.
- **SSH Port-Forward Half-Close Propagation**: Fixed TCP half-close propagation for SSH port forwards after receiving remote EOF.
- **Saved-Connections Filter Escape Behavior**: Fixed Escape handling in the saved-connections filter field.
- **File Picker Escape Suppression During Replace Confirmation**: Fixed Escape handling so pressing Escape does not prematurely dismiss the file picker while a replace confirmation prompt is active.
- **File Picker Back-History Cap**: Enforced a 64-entry cap on the file picker back-navigation history.
- **AI Assistant Chat-Only `task_goal` Omission**: Fixed the SSH AI Assistant so chat-only sessions omit `task_goal` payloads when no task goal is active.

## 6.40.1-5.fc45

Rolls up user-facing improvements and stability fixes from `6.40.1.1` through `6.40.1.5` for Fedora 45 x86_64 (GNOME/Wayland).

### Interface & Productivity
- **Interactive Schematic Split Layouts on Tab Long-Press**: Holding the left mouse button on any terminal tab opens a schematic popup of 6 split layouts (50/50, 65/35, top/bottom, 1+2, 2+1, and 2×2) with dynamic hover highlighting; clicking a sector switches the workspace into that split layout and places the tab into the chosen sector.
- **Direct Sector Placement While Split Is Active**: Once a split layout is active, holding the left mouse button on another terminal tab opens a single schematic of the active split so you can click the target sector directly without re-choosing the layout.
- **Reset Split Toolbar Icon**: Adds a dedicated **Reset split** icon button placed immediately after the tab search button and before the tab strip while a split layout is active.
- **Active Split Tab Highlight**: Highlights every terminal tab participating in the active split layout with a bright green outline.
- **Persistent Split Layout for Pinned Tabs**: Restores the active split layout, divider ratios, and exact sector positions of pinned tabs across application restarts.
- **Tab Context Menu Split & Reset Split**: Right-clicking a terminal tab provides **Split screen** / **Choose a split sector** and **Reset split** (while a split is active).
- **Drag-and-Drop Tabs Into Split Sectors**: Dragging any terminal tab onto a visible split sector highlights the sector in green and attaches the tab there on drop.

### Bug Fixes
- **Terminal Paste Preview Deadlock**: Fixed a deadlock that could occur when opening or resolving the terminal paste preview.
- **SMB Address UTF-8 Slicing Panic**: Fixed a panic when slicing SMB addresses containing multi-byte UTF-8 characters.
- **SSH Port-Forward Half-Close Propagation**: Fixed TCP half-close propagation for SSH port forwards after receiving remote EOF.
- **Saved-Connections Filter Escape Behavior**: Fixed Escape handling in the saved-connections filter field.
- **File Picker Escape Suppression During Replace Confirmation**: Fixed Escape handling so pressing Escape does not prematurely dismiss the file picker while a replace confirmation prompt is active.
- **File Picker Back-History Cap**: Enforced a 64-entry cap on the file picker back-navigation history.
- **AI Assistant Chat-Only `task_goal` Omission**: Fixed the SSH AI Assistant so chat-only sessions omit `task_goal` payloads when no task goal is active.

## 6.40.1.4

Adds drag-and-drop tab placement into active split sectors and a Reset Split action in the tab right-click context menu.

### Interface & Productivity
- **Drag-and-Drop Tabs Into Split Sectors**: Dragging any terminal tab onto a visible split sector highlights the target sector in green and attaches the tab there on drop, automatically detaching whatever tab previously occupied that sector.
- **Tab Context Menu Reset Split**: Right-clicking a terminal tab while a split layout is active now displays **Reset split** right below **Choose a split sector**, matching the Reset Split toolbar icon.

## 6.40.1.3

Preserves the active split layout, divider ratios, and exact sector positions of pinned tabs across application restarts, and adds a Split command to the tab right-click context menu.

### Interface & Productivity
- **Persistent Split Layout for Pinned Tabs**: When a split layout is active and contains pinned tabs, closing and reopening QUASAR now automatically restores not only the pinned tabs, but also the exact split layout (`50/50`, `65/35`, stacked, `1+2`, `2+1`, `2×2`), divider ratios, and each pinned tab's exact sector position.
- **Tab Context Menu Split Action**: Right-clicking a terminal tab now includes a **Split screen** / **Choose a split sector** action that opens the same interactive schematic split layout or active-split sector picker as long-pressing the left mouse button.

## 6.40.1.2

Places the Reset Split toolbar icon right after the tab search button (before the tabs) and highlights tabs participating in an active split with a bright green border.

### Interface
- **Reset Split Button Placement**: Moves the **Reset split** icon immediately after the magnifying-glass tab search button and directly before the tab strip.
- **Active Split Tab Highlight**: Adds a bright green outline to every terminal tab currently participating in the active split layout so split members are immediately recognizable in the tab bar.

## 6.40.1.1

Replaces the legacy terminal split controls with interactive schematic long-press tab splitting, slotted sectors, and a dedicated Reset Split toolbar icon.

### Interface & Productivity
- **Interactive Schematic Split Layouts on Tab Long-Press**: Holding the left mouse button on any terminal tab opens a schematic popup of 6 split layouts (50/50, 65/35, top/bottom, 1+2, 2+1, and 2×2) with dynamic hover highlighting; clicking a sector immediately switches the workspace into that split layout and places the tab into the chosen sector.
- **Direct Sector Placement While Split Is Active**: Once a split layout is active, holding the left mouse button on another terminal tab opens a single schematic of the active split (showing occupied and free sectors) so you can click the target sector directly without re-choosing the layout.
- **Dedicated Reset Split Icon**: Replaces the old split toggle button, layout dropdown, and legacy pane-management menu items with a clean **Reset split** icon button that appears in the tab bar only while a split layout is active.

## 6.40.0.1

Introduces a standalone native Windows x64 installer with QUASAR cosmic hero artwork and 75%–175% DPI scaling, brings end-to-end SSH AI Assistant conversation continuity with full 64 KiB replies and safe retry, stabilizes long-lived SSH sessions and terminal clipboard copy/paste, and adds a dedicated Snippets icon.

### Updates & Platform
- **Standalone Native Windows Installer (`QUASAR-6.40.0.1-win64-setup.exe`)**: Introduces a zero-dependency native Win32 GUI installer with a procedural QUASAR cosmic hero artwork panel, double-buffered rendering, dynamic `75%`–`175%` DPI scaling (`WM_DPICHANGED`), custom folder selection, Start Menu/Desktop shortcuts, Windows **Installed apps** registration with `uninstall.exe` (preserving user profile and Vault data), embedded SHA-256/`manifest.json` verification, transactional rollback, and `--silent` deployment.
- **Seamless In-App Windows Auto-Update**: Automatically prefers `QUASAR-<version>-win64-setup.exe` on Windows when updating from the in-app banner or What's New dialog (falling back to `.zip` with fast .NET `SHA256` verification and a native 5-stage progress window for older releases), cleanly closes the running instance, and relaunches the updated application.

### New Features
- **Full 64 KiB AI Replies & Empty-Reply Detection**: Removes the hidden 4096-character truncation on SSH AI Assistant responses, displays complete replies up to 64 KiB with collapsible **Show full text** controls and full-text copy/persistence, and reports empty or fully redacted responses clearly with a retry action instead of blank bubbles.
- **Safe Failed-Question Recovery Without Duplicate SSH Commands**: Preserves unanswered AI questions across timeouts, broken streams, generation limits, and format errors with explicit **Retry question** and **Edit** controls, double-click protection, screen-change context preview, and model-only retry after already-sent SSH commands so commands are never executed twice.
- **Reliable Parallel-Tab AI History & Persistent Status Strip**: Tracks per-tab AI history with monotonic entry sequence numbers, write-error rollback, and SSH profile identity isolation across 100+ messages regardless of tab close order; displays a unified pause/status bar next to the composer across all 6 languages and `75%`–`175%` DPI with live durations, 15-second prompt-wait explanations, scrollback return, accurate repeated-read detection, and distinct step/budget/window limits.
- **Editable Task Goal & Confirmed-Steps Continuity**: Adds an editable local **Task goal** field and confirmed-steps summary (distinguishing sent vs confirmed commands) that stay pinned across 30+ exchanges, a **New task** reset action, explicit session-break isolation notices after reconnect, safe **Insert into draft** actions, and explicit context-shortage choices before sending.

### Bug Fixes
- **Long-Lived SSH Connections Without Spurious Reconnects**: Switches SSH keepalive probes to non-blocking `want_reply = false`, keeps keepalives active while the window is minimized or hidden, tolerates up to 6 consecutive 15-second timeouts instead of disconnecting on a single 3-second stall, and extends Windows `TCP_MAXRT` to `600 s` (`keepaliveinterval = 30 s`).
- **Reliable SSH Terminal Clipboard Copy & Paste**: Requests immediate repaints on `RequestPaste`/`RequestCopy` so idle and minimalist terminal pastes never stall or expire, prevents stale label selections from overwriting terminal `copy_on_select`, writes new clipboard text before revoking Vault overlays (zeroizing secrets without `EmptyClipboard()` races), and adds `ClipboardOccupied` retries (`12 × 15 ms`) for Windows clipboard reads/writes.

### Interface
- **Dedicated SSH Toolbar Snippets Icon**: Replaces the duplicate play-triangle icon on the SSH command toolbar with a distinct `</>` vector icon (`Icon::Snippets`) so Snippets are immediately distinguishable from Macros across `75%`–`175%` DPI.
- Synchronized with Fedora `6.40.0-1.fc45` from the same source tree.

## 6.40.0-1.fc45

Brings end-to-end SSH AI Assistant conversation continuity with full 64 KiB replies and safe retry, fixes long-lived SSH disconnects and Wayland clipboard selection races, and adds a dedicated Snippets toolbar icon for Fedora 45 x86_64 (GNOME/Wayland).

### New Features
- **Full 64 KiB AI Replies & Empty-Reply Detection**: Removes the hidden 4096-character truncation on SSH AI Assistant responses, displays complete replies up to 64 KiB with collapsible **Show full text** controls and full-text copy/persistence, and reports empty or fully redacted responses clearly with a retry action.
- **Safe Failed-Question Recovery Without Duplicate SSH Commands**: Preserves unanswered AI questions across timeouts, broken streams, generation limits, and format errors with explicit **Retry question** and **Edit** controls, double-click protection, screen-change context preview, and model-only retry after already-sent SSH commands so commands are never executed twice.
- **Reliable Parallel-Tab AI History & Persistent Status Strip**: Tracks per-tab AI history with monotonic entry sequence numbers, write-error rollback, and SSH profile identity isolation across 100+ messages regardless of tab close order; displays a unified pause/status bar next to the composer across all 6 languages and `75%`–`175%` DPI with live durations, 15-second prompt-wait explanations, scrollback return, accurate repeated-read detection, and distinct step/budget/window limits.
- **Editable Task Goal & Confirmed-Steps Continuity**: Adds an editable local **Task goal** field and confirmed-steps summary (distinguishing sent vs confirmed commands) that stay pinned across 30+ exchanges, a **New task** reset action, explicit session-break isolation notices after reconnect, safe **Insert into draft** actions, and explicit context-shortage choices before sending.

### Bug Fixes
- **Long-Lived SSH Connections Without Spurious Reconnects**: Switches SSH keepalive probes to non-blocking `want_reply = false`, keeps keepalives active while the window is minimized or hidden, and tolerates up to 6 consecutive 15-second timeouts instead of disconnecting on a single 3-second stall.
- **Reliable SSH Terminal Clipboard Copy & Paste on Wayland & X11**: Fixes Wayland `wl_data_source` clipboard selection races (setting the new selection before destroying the previous source and updating pointer serials), requests immediate repaints on `RequestPaste`/`RequestCopy` in idle/minimalist mode, prevents stale label selections from overwriting terminal `copy_on_select`, and revokes Vault clipboard overlays without blocking `wl-paste` calls on the UI thread.

### Interface
- **Dedicated SSH Toolbar Snippets Icon**: Replaces the duplicate play-triangle icon on the SSH command toolbar with a distinct `</>` vector icon (`Icon::Snippets`) so Snippets are immediately distinguishable from Macros across `75%`–`175%` DPI.
- Synchronized with Windows `6.40.0.1` from the same source tree.

## 6.39.1.5

Improves SSH AI Assistant continuity across long conversations, full 64 KiB reply display without silent truncation, failed-question recovery without re-executing SSH commands, parallel-tab history persistence, persistent pause diagnostics, and user-controlled task goals.

### AI Assistant & SSH Continuity
- **Full 64 KiB Replies & Empty-Reply Detection**: Removes the hidden 4096-character truncation on assistant responses, displays replies up to 64 KiB with collapsible "Show full text" controls and full-text copy/persistence, and detects empty, whitespace-only, or fully redacted replies with an explicit reason and retry action instead of silent empty bubbles.
- **Safe Failed-Question Recovery**: Preserves unanswered questions across timeouts, broken streams, generation limits, and format errors with explicit "Retry question" and "Edit" controls, double-click protection, screen-change context preview, and model-only retry after already-sent SSH commands so commands are never executed twice.
- **Reliable Parallel-Tab History Persistence**: Replaces length-based indexing with monotonic entry sequence tracking and rollback on write errors so parallel tabs on the same host never lose entries past 48/100 messages regardless of tab close order, while isolating histories across different SSH profile identities.
- **Persistent Status Strip & Accurate Pause Diagnostics**: Displays a unified status bar next to the composer in both normal and compact panels across all 6 languages and 75%–175% DPI, showing live durations, 15-second prompt-wait explanations, scrollback return controls, accurate repeated-read detection, and distinct step/budget/window limits.
- **Task Goal & Context Management**: Adds an editable local "Task goal" field and confirmed-steps summary (distinguishing sent vs confirmed commands) that stay pinned across 30+ exchanges, a "New task" reset action, explicit session-break isolation notices after reconnect, safe "Insert into draft" actions, and explicit context-shortage choices before sending.

## 6.39.1-5.fc45

Brings all `6.39.1` improvements to Fedora 45 x86_64 (GNOME/Wayland), including full AI Assistant chat continuity, long-lived SSH stability, Wayland clipboard fixes, and the redesigned Snippets toolbar icon.

### AI Assistant & SSH Continuity
- **Full 64 KiB Replies & Empty-Reply Detection**: Displays complete assistant responses up to 64 KiB with collapsible controls, preserves them across reloads, and reports empty or fully redacted replies clearly with a retry action.
- **Safe Failed-Question Recovery & Parallel-Tab Persistence**: Recovers unanswered questions with single-shot retry (never re-running already-sent SSH commands), tracks parallel-tab history by monotonic sequence with write-error rollback, and isolates sessions by SSH identity fingerprint.
- **Persistent Status Bar & Task Goal Control**: Adds a persistent pause/status strip next to the input composer in both normal and compact panels, accurate repeated-read detection, an editable local "Task goal" with confirmed steps pinned across 30+ exchanges, and a "New task" reset action.

### SSH, Clipboard & Interface
- **Long-Lived SSH Connections & Reliable Wayland Clipboard**: Eliminates spurious SSH keepalive disconnects and fixes Wayland `wl_data_source` clipboard selection races and idle-mode paste repaints.
- **Clearer SSH Toolbar Snippets Icon**: Uses a dedicated `</>` vector icon (`Icon::Snippets`) on the SSH command toolbar.

## 6.39.1.4

Upgrades the native Windows installer (`QUASAR-6.39.1.4-win64-setup.exe`) with a left-side QUASAR cosmic hero artwork panel, double-buffered flicker-free rendering, and dynamic DPI scaling across `75%`–`175%`.

### Interface
- **Redesigned Windows Installer with Left Hero Artwork & `75%`–`175%` Scaling**: Adds a dedicated left-side procedural QUASAR accretion-disk artwork panel with wordmark, version pill, and brand footer, double-buffered GDI rendering, rounded-corner buttons and progress bar, connected 5-stage progress timeline, `AdjustWindowRectExForDpi` exact client sizing, and live `WM_DPICHANGED` adaptation across `75%`, `100%`, `125%`, `150%`, and `175%` scales.

## 6.39.1.3

Adds a standalone native Windows x64 installer (`QUASAR-<version>-win64-setup.exe`) with dark DPI-aware Win32 GUI, Start Menu/Desktop shortcuts, Windows Apps & Features registration, clean uninstaller, and automatic integration with QUASAR's in-app updater.

### Updates & Platform
- **Standalone Native Windows Installer (`QUASAR-6.39.1.3-win64-setup.exe`)**: Introduces a zero-dependency native Win32 GUI installer carrying the complete verified release payload (with SHA-256 and `manifest.json` integrity checks), custom installation folder selection, Start Menu and Desktop shortcuts, per-user Windows **Installed apps** registration with `uninstall.exe` (preserving user profile and Vault data on uninstall), transactional rollback on error, and silent deployment (`--silent`).
- **Seamless In-App Auto-Update via Native Setup**: Automatically prefers `QUASAR-<version>-win64-setup.exe` on Windows when available (falling back to `.zip` for older releases), closes the running QUASAR instance cleanly, displays live step-by-step installation progress, and relaunches the updated application automatically.

## 6.39.1.2

Fixes unexpected SSH session drops/reconnects during long-lived or background sessions and stabilizes Windows clipboard copy/paste from the SSH terminal.

### Bug Fixes
- **Long-Lived SSH Connections Without Spurious Reconnects**: Switches SSH workspace keepalive to non-blocking `want_reply = false`, keeps keepalive probes active even when the QUASAR window is minimized or hidden, removes the 3-second single-strike disconnect timeout (tolerating up to 6 consecutive 15-second timeouts), and extends Windows WinSock `TCP_MAXRT` to `600 s` (`keepaliveinterval = 30 s`) so healthy SSH sessions stay connected until explicitly closed.
- **Reliable SSH Terminal Clipboard Copy & Paste (Windows & Wayland)**: Requests an immediate repaint whenever `ViewportCommand::RequestPaste`/`RequestCopy` queues a clipboard event so idle/minimalist terminal pastes never stall or expire; prevents stale `LabelSelectionState` drag-releases from overwriting terminal `copy_on_select`; writes new clipboard text before revoking active Vault overlays (zeroizing secrets without `EmptyClipboard()` races or Linux `wl-paste` UI-thread deadlocks); adds transient `ClipboardOccupied` retries (`12 × 15 ms`) for Windows `arboard` reads/writes; and fixes a Wayland `wl_data_source` selection race where replacing or updating the clipboard destroyed the new selection source.

## 6.39.1.1

Adds a visible native Windows update installer window with step-by-step progress and faster SHA-256 verification, and redraws the SSH command toolbar Snippets icon for clear visual distinction.

### Updates & Platform
- **Native Windows Update Installer Window**: After QUASAR downloads an update and closes, a dedicated dark-themed DPI-aware Windows installer window appears with the version transition (`old -> new`), a 5-stage progress checklist (waiting for close, package verification, backup, file installation with file counter and percentage, and relaunch), automatic rollback status on error, and seamless handoff until the updated QUASAR window opens.
- **Faster Windows Update Integrity Verification**: Replaces per-file PowerShell `Get-FileHash` cmdlet overhead with direct .NET `SHA256` streaming while preserving full cryptographic verification before and during every file replacement.

### Interface
- **Clearer SSH Toolbar Snippets Icon**: Replaces the duplicate play-triangle icon on the SSH command toolbar with a dedicated `</>` vector icon (`Icon::Snippets`) so Snippets are immediately distinguishable from Macros at all DPI scales (`75%`–`175%`).

## 6.39.0.1

Major release introducing low-latency terminal rendering with interactive SSH input priority, 1-second hold and fast double-tap `Shift`/`Alt` SSH quick submenus, keyboard-layout indicators on the terminal cursor and all password/Vault fields, a live selectable RDP connection log terminal with TLS 1.2 compatibility fallback, real authenticated RDP/SSH connection tests, quick per-group `+` connection creation, Smart Paste Guard, `PROD`/`STG`/`LAB` environment barriers, unified `Ctrl+K` Command Palette, tear-off session windows, terminal output highlighting, `OSC 8`/`OSC 133`, staged `Run on N Hosts`, built-in `ZMODEM` and `ssh-copy-id`, full OpenSSH SFTP, named Vault credentials and `known_hosts` manager, read-only Enterprise Policy mode, and a modular workspace architecture.

### Performance
- **High-Throughput Terminal Rendering & Interactive SSH Priority**: Enables `TCP_NODELAY` on SSH sockets, wakes the SSH shell worker immediately on keystrokes and socket echo, yields background `/proc` and cross-OS monitoring during interactive typing, batches terminal cell backgrounds, box-drawing glyphs, and underlines into shared meshes, caches printable ASCII and repeated glyphs across colors, skips BiDi layout work on non-RTL screens, snaps smooth cursor movement on single typing steps, and sets `desired_maximum_frame_latency = 1` on Windows Direct3D 12.
- **Graphics Modes (`LowPower`, Direct3D 12 WARP `Software`, `HighPerformance`)**: Defaults to integrated `LowPower` graphics, routes `Software` mode on Windows through Direct3D 12 WARP with automatic Glow/OpenGL fallback so sessions run reliably without a discrete GPU, and compacts inactive terminal buffers on tab switches.
- **Minimalist Interface Mode**: Adds a **Minimalist interface** toggle alongside **Animation** in the setup wizard and Appearance settings, disabling animations, glows, and quasar backdrop motion, switching the update indicator to a calm static text label, and keeping `0` idle UI repaints.

### Terminal
- **SSH Quick Menus (`Shift` / `Alt`) — 1-Second Hold + Fast Double-Tap**: Holding `Shift` (Passwords) or `Alt` (Command History) for `1000 ms` (configurable) or quickly double-tapping `Shift` / `Alt` opens the popup quick submenu with `1`–`9` shortcuts right at the cursor, without triggering on normal `Shift+key` typing or `Alt+Shift` layout switches.
- **Keyboard Layout Cursor & Password Field Indicators**: Renders the terminal cursor and every masked password and Vault input border in green when the active keyboard layout is English and orange for any other layout, giving instant visual feedback before typing.
- **Terminal Output Highlighting & Rules Editor**: Adds 6 built-in presets (Errors, Warnings, Success, Network IPv4/IPv6/MAC, URLs/Paths, HTTP/ISO timestamps) and a native Rules Editor with custom regex patterns, per-row viewport caching, non-blocking JSON export/import, automatic disable on `alternate screen`, and preservation of native ANSI colors.
- **Clickable `OSC 8` Hyperlinks & `OSC 133` Shell Integration**: Adds sparse per-row `OSC 8` hyperlink tracking with scheme blocking, domain-spoofing protection, and in-app protocol URI opening; adds `OSC 133` Bash/Zsh/Fish hooks with `$?` preservation, `Ctrl+Shift+PageUp`/`PageDown` prompt navigation, error gutter markers, block folding, and one-click **Copy last command output**.
- **Built-in `ZMODEM` (`sz` / `rz`) Transfers**: Adds a pure-Rust in-band `ZMODEM` engine across SSH, Serial, and Telnet with automatic raw stream handling, strict filename sanitization, non-overwriting `.part` staging, two-step `PROD` confirmation, ConPTY safety protection on Windows, and clean `Ctrl+X` cancellation.
- **Session Auto-Logging & HTML/TXT Export**: Adds per-profile and global auto-logging with path templates, `Plain` and `Raw` modes, ISO-8601 timestamps, size-based line-boundary rotation, loud error banners with optional input locking across SSH/Serial/Telnet/Local/WinRM, and instant CSP-protected HTML or plain TXT export.

### New Features
- **Global SSH Monitoring Toggle & Compact Status Bar**: Adds a single persistent **Monitoring** checkbox directly in the compact SSH terminal status bar (and in **Settings → Confirmations and remembered decisions**). Disabling it hides all monitoring labels/charts across every SSH session and stops background server metric polling.
- **RDP Live Connection Log Terminal & TLS 1.2 Compatibility Fallback**: Replaces the connecting animation during RDP establishment with a dark monospace connection log terminal detailing endpoint, account, route/gateway/proxy/SSH tunnel, TLS verification, authentication, logon, and channels (without logging secrets), keeping the selectable log open on failure; automatically retries direct RDP TLS upgrades with OpenSSL TLS 1.2 compatibility cipher suites when Windows Schannel or corporate firewalls reset TLS 1.3 handshakes while preserving strict certificate validation.
- **Real RDP & SSH Connection Tests, RDP Ping Markers & SSH Vault Save Prompt**: Upgrades **Test connection** in both RDP and SSH connection cards to run real authenticated connections and disconnect cleanly on success, displays reachability ping markers on saved RDP cards, prompts to save manually entered SSH passwords (including keyboard-interactive logins) in the Vault on success, and stops automatic SSH reconnect loops when the user cancels authentication.
- **Run on N Hosts with Canary & Diff**: Runs non-interactive SSH commands across selected profiles or groups through a staged pipeline (`Non-PROD Canary`, `Non-PROD Batch`, explicit `PROD` confirmation, `PROD Canary`, and `PROD Batch`) with `ProxyJump`/agent/Vault support, stop-on-error and 3-auth-failure lockout protection, identical-output grouping with line-by-line diff, redacted execution logs, and off-UI-thread JSON/TSV/XLSX export.
- **Built-in `ssh-copy-id` Public Key Deployment**: Deploys verified `ssh-key` public keys from the Key Generator, saved SSH cards, or active SSH tabs (including Quick Connect and `ProxyJump`) over `stdin` without shell variable interpolation, enforcing `0700`/`0600` permissions, duplicate checks, SELinux context restore, and one-click profile key binding.
- **External Session Importers & Full OpenSSH Config**: Adds read-only import parsers with protocol preview for `.mxtsessions`/`.moba` INI bundles, `.reg` registry and Unix session directories, XXE-hardened XML/INI trees, and full OpenSSH `config` (`Include` globs, `ProxyJump` aliases, `ProxyCommand`, and `Match host`).

### Security
- **Smart Paste Guard & Unified Clipboard Input**: Intercepts multi-line pastes (all 8 break types), single trailing line breaks on `PROD` sessions, and hidden C0/C1, zero-width, and Bidi-override characters across `Ctrl+Shift+V`, `Shift+Insert`, mouse paste, history popups, compatibility line mode, macros, and `Broadcast` with **Paste**, **Paste without line breaks**, and **Cancel** actions; unifies `Ctrl+Shift+C`/`Ctrl+Insert` copying and adds configurable `Copy on select` and mouse paste modes.
- **Environment Labels (`PROD` / `STG` / `LAB`) & Production Barriers**: Adds built-in and custom environment labels (`environments.json`) across SSH, RDP, VNC, FTP/SFTP, and Serial/Telnet profiles with distinct shape badges, a `2pt` crimson top stripe on active and detached `PROD` tabs, default `Broadcast` exclusion for `PROD`, and `[PROD]` banners blocking `Enter` repeats on close, delete, and `sudo` save dialogs.
- **Named Vault Credentials & `known_hosts` Manager**: Adds reusable named credentials in the encrypted Vault with host-pattern scoping (including `[IPv6]:port` and FQDN), plaintext-protocol protection, automatic `AuthFailed` rejection tracking, and inclusion in encrypted backups; adds a native **Known Hosts** manager covering QUASAR and `~/.ssh/known_hosts` (hashed `|1|` lookup, `@revoked` blocking, atomic `.bak` removal) plus a pre-filled 6-character SHA-256 fingerprint confirmation on changed host keys.
- **Organization Policy Mode (Read-Only System Policy)**: Adds system-managed policy enforcement via `HKLM\SOFTWARE\Policies\QZARTEC\QUASAR` and ACL-verified `%ProgramData%\QZARTEC\QUASAR\policy.json` (`ssh-only` and `airgapped` presets, fail-closed validation, ADMX/ADML templates, and PowerShell setup script).

### SSH & Files
- **SSH KEX Diagnostics & Full OpenSSH SFTP (`ssh -s sftp`)**: Adds automatic retry and OpenSSH fallback on `LIBSSH2_ERROR_KEX_FAILURE (-5)` with a post-error `SSH_MSG_KEXINIT` algorithm probe, strictly disables legacy SHA-1/DSS algorithms unless explicitly confirmed per profile, and runs a full binary SFTP v3 backend over `ssh -s sftp` with hardened `SSH_ASKPASS`, `posix-rename`, `hardlink`, atomic `sudo` editing, and verified moves.
- **Interactive SFTP Conflict Cards, SMB & AWS S3 Upgrades**: Adds non-blocking conflict resolution (`Overwrite`, `Skip`, `Keep renamed`, `If newer`) across OpenSSH SFTP, `libssh2` SFTP, and local transfers plus **Open terminal here**; enhances SMB/network shares (safe lease replacement, explicit Disconnect, cancellable TCP `:445` preflight, UNC/URI parsing, named Commander endpoints) and AWS S3 (reordered Bucket/Endpoint fields, exact STS cleanup, decoupled proxy, `x-amz-bucket-region` auto-retry, validated `Range` resume, streaming upload progress, and virtualized keyboard-navigable object browser).

### Interface
- **Quick Add Connection to Group (`+` on Group Header)**: Adds an inline `+` button right after each group name in Saved Connections that opens the new-connection menu with the **Group** field (including nested subgroups) pre-filled for SSH, RDP, FTP/SFTP, SMB, NFS, AWS S3, VNC, and Serial/Telnet.
- **File Picker Tree Click & Nested Modal Fixes**: Moves the file picker background focus/context-menu interaction behind directory rows, file rows, sort headers, and scrollbars so clicking and double-clicking works reliably in both compact and standard file pickers, and fixes nested modal stack handling so parent connection dialogs stay visible while disabled behind child pickers on Windows.
- **Confirmations & Remembered Decisions Center & Settings Redesign**: Adds a unified **Settings → Confirmations and remembered decisions** page (searchable from Command Palette across all 6 languages) with a "Modified only" filter and one-click restore, redesigns the Settings menu with clean side submenus and single-line dynamic widths across all 6 languages (`75–175%` DPI), and surfaces **Trusted Certificates** directly in RDP/VNC/FTPS forms.
- **Tear-Off Session Windows & Unified Command Palette (`Ctrl+K` / `Ctrl+Shift+P`)**: Detach SSH, Local, Serial, Telnet, and RDP tabs into separate native windows with full keyboard capture, live detached RDP rendering/fullscreen, and isolated `SSH Explorer`/AI panels; search open/detached tabs, Quick Connect targets, saved connections, and commands from one palette.
- **Tab Management, Cold Tabs, Wave Launcher, Workspace Sets & Desktop UX**: Adds **Copy host address**, **Copy as `ssh` command**, **Close other / to the right**, `Ctrl+Shift+T` **Reopen closed tab** in Cold Tab mode, preserved scrollback across reconnects, 4-way wave launching holding `PROD` tabs cold, named **Workspace Sets** (`workspaces.json`), standardized right-click menus, full keyboard navigation across Saved Connections/Commander/SSH Explorer/Vault/S3/Tab Picker, RDP failure diagnostics with confirmed **Retry without NLA**, Image Viewer fullscreen navigation, VNC clipboard sync, Win32 native maximize-button window tiling (`HTMAXBUTTON`), and Serial presets with native Windows Overlapped COM I/O.

### Updates & Platform
- **Modular Workspace Architecture**: Organizes internal UI foundations, optional AI integrations, native RDP stack, and standalone tools into dedicated Cargo workspace crates (`quasar-base`, `quasar-ai`, `quasar-rdp`, and `quasar-tools`) linked into the single `QUASAR.exe` executable with unchanged external dependencies, saved profile compatibility, encrypted vault storage, and six-language localization.
- Synchronized with Fedora `6.39.0-1.fc45` from the same source tree.

## 6.39.0-1.fc45

Major release introducing low-latency terminal rendering with interactive SSH input priority, 1-second hold and fast double-tap `Shift`/`Alt` SSH quick submenus, keyboard-layout indicators on the terminal cursor (GNOME Wayland & X11) and all password/Vault fields, a live selectable RDP connection log terminal with TLS 1.2 compatibility fallback, real authenticated RDP/SSH connection tests, quick per-group `+` connection creation, Smart Paste Guard, `PROD`/`STG`/`LAB` environment barriers, unified `Ctrl+K` Command Palette, tear-off session windows, terminal output highlighting, `OSC 8`/`OSC 133`, staged `Run on N Hosts`, built-in `ZMODEM` and `ssh-copy-id`, full OpenSSH SFTP, named Vault credentials and `known_hosts` manager, read-only Linux Enterprise Policy mode, and a modular workspace architecture.

### Performance
- **High-Throughput Terminal Rendering & Interactive SSH Priority**: Enables `TCP_NODELAY` on SSH sockets, wakes the SSH shell worker immediately via `poll()` on keystrokes and socket echo, yields background `/proc` and cross-OS monitoring during interactive typing, batches terminal cell backgrounds, box-drawing glyphs, and underlines into shared meshes, caches printable ASCII and repeated glyphs across colors, skips BiDi layout work on non-RTL screens, and snaps smooth cursor movement on single typing steps.
- **Graphics Modes & Minimalist Interface**: Adds `LowPower`, `Software` (OpenGL/Glow fallback), and `HighPerformance` graphics modes, compacts inactive terminal buffers on tab switches, and adds a **Minimalist interface** toggle disabling animations, glows, and quasar backdrop motion with `0` idle UI repaints.

### Terminal
- **SSH Quick Menus (`Shift` / `Alt`) — 1-Second Hold + Fast Double-Tap**: Holding `Shift` (Passwords) or `Alt` (Command History) for `1000 ms` (configurable) or quickly double-tapping `Shift` / `Alt` opens the popup quick submenu with `1`–`9` shortcuts right at the cursor, without triggering on normal `Shift+key` typing or `Alt+Shift` layout switches.
- **Keyboard Layout Cursor & Password Field Indicators**: Renders the terminal cursor and every masked password and Vault input border in green when the active keyboard layout is English and orange for any other layout, using non-blocking GNOME Wayland (`gsettings`) and X11 (`XkbGetState`) layout tracking.
- **Terminal Output Highlighting & Rules Editor**: Adds 6 built-in presets (Errors, Warnings, Success, Network IPv4/IPv6/MAC, URLs/Paths, HTTP/ISO timestamps) and a native Rules Editor with custom regex patterns, per-row viewport caching, non-blocking JSON export/import, automatic disable on `alternate screen`, and preservation of native ANSI colors.
- **Clickable `OSC 8` Hyperlinks & `OSC 133` Shell Integration**: Adds sparse per-row `OSC 8` hyperlink tracking with scheme blocking, domain-spoofing protection, and in-app protocol URI opening; adds `OSC 133` Bash/Zsh/Fish hooks with `$?` preservation, `Ctrl+Shift+PageUp`/`PageDown` prompt navigation, error gutter markers, block folding, and one-click **Copy last command output**.
- **Built-in `ZMODEM` (`sz` / `rz`) Transfers**: Adds a pure-Rust in-band `ZMODEM` engine across SSH, Serial, and Telnet with automatic raw stream handling, strict filename sanitization, non-overwriting `.part` staging, two-step `PROD` confirmation, and clean `Ctrl+X` cancellation.
- **Session Auto-Logging & HTML/TXT Export**: Adds per-profile and global auto-logging with path templates, `Plain` and `Raw` modes, ISO-8601 timestamps, size-based line-boundary rotation, loud error banners with optional input locking across SSH/Serial/Telnet/Local, and instant CSP-protected HTML or plain TXT export.

### New Features
- **Global SSH Monitoring Toggle & Compact Status Bar**: Adds a single persistent **Monitoring** checkbox directly in the compact SSH terminal status bar (and in **Settings → Confirmations and remembered decisions**). Disabling it hides all monitoring labels/charts across every SSH session and stops background server metric polling.
- **RDP Live Connection Log Terminal & TLS 1.2 Compatibility Fallback**: Replaces the connecting animation during RDP establishment with a dark monospace connection log terminal detailing endpoint, account, route/gateway/proxy/SSH tunnel, TLS verification, authentication, logon, and channels (without logging secrets), keeping the selectable log open on failure; automatically retries direct RDP TLS upgrades with OpenSSL TLS 1.2 compatibility cipher suites when remote servers or corporate firewalls reset TLS 1.3 handshakes while preserving strict certificate validation.
- **Real RDP & SSH Connection Tests, RDP Ping Markers & SSH Vault Save Prompt**: Upgrades **Test connection** in both RDP and SSH connection cards to run real authenticated connections and disconnect cleanly on success, displays reachability ping markers on saved RDP cards, prompts to save manually entered SSH passwords (including keyboard-interactive logins) in the Vault on success, and stops automatic SSH reconnect loops when the user cancels authentication.
- **Run on N Hosts with Canary & Diff**: Runs non-interactive SSH commands across selected profiles or groups through a staged pipeline (`Non-PROD Canary`, `Non-PROD Batch`, explicit `PROD` confirmation, `PROD Canary`, and `PROD Batch`) with `ProxyJump`/agent/Vault support, stop-on-error and 3-auth-failure lockout protection, identical-output grouping with line-by-line diff, redacted execution logs, and off-UI-thread JSON/TSV/XLSX export.
- **Built-in `ssh-copy-id` Public Key Deployment**: Deploys verified `ssh-key` public keys from the Key Generator, saved SSH cards, or active SSH tabs (including Quick Connect and `ProxyJump`) over `stdin` without shell variable interpolation, enforcing `0700`/`0600` permissions, duplicate checks, SELinux context restore, and one-click profile key binding.
- **External Session Importers & Full OpenSSH Config**: Adds read-only import parsers with protocol preview for `.mxtsessions`/`.moba` INI bundles, `.reg` registry and Unix session directories, XXE-hardened XML/INI trees, and full OpenSSH `config` (`Include` globs, `ProxyJump` aliases, `ProxyCommand`, and `Match host`).

### Security
- **Smart Paste Guard & Unified Clipboard Input**: Intercepts multi-line pastes (all 8 break types), single trailing line breaks on `PROD` sessions, and hidden C0/C1, zero-width, and Bidi-override characters across `Ctrl+Shift+V`, `Shift+Insert`, mouse paste, history popups, compatibility line mode, macros, and `Broadcast` with **Paste**, **Paste without line breaks**, and **Cancel** actions; unifies `Ctrl+Shift+C`/`Ctrl+Insert` copying and adds configurable `Copy on select` and mouse paste modes.
- **Environment Labels (`PROD` / `STG` / `LAB`) & Production Barriers**: Adds built-in and custom environment labels (`environments.json`) across SSH, RDP, VNC, FTP/SFTP, and Serial/Telnet profiles with distinct shape badges, a `2pt` crimson top stripe on active and detached `PROD` tabs, default `Broadcast` exclusion for `PROD`, and `[PROD]` banners blocking `Enter` repeats on close, delete, and `sudo` save dialogs.
- **Named Vault Credentials & `known_hosts` Manager**: Adds reusable named credentials in the encrypted Vault with host-pattern scoping (including `[IPv6]:port` and FQDN), plaintext-protocol protection, automatic `AuthFailed` rejection tracking, and inclusion in encrypted backups; adds a native **Known Hosts** manager covering QUASAR and `~/.ssh/known_hosts` (hashed `|1|` lookup, `@revoked` blocking, atomic `.bak` removal) plus a pre-filled 6-character SHA-256 fingerprint confirmation on changed host keys.
- **Organization Policy Mode (Read-Only Linux System Policy)**: Adds root-owned `/etc/quasar-terminal/policy.json` (`uid == 0`, `(mode & 0o022) == 0`) support (`ssh-only` and `airgapped` presets, fail-closed validation, and `install-policy.sh`).

### SSH & Files
- **SSH KEX Diagnostics & Full OpenSSH SFTP (`ssh -s sftp`)**: Adds automatic retry and OpenSSH fallback on `LIBSSH2_ERROR_KEX_FAILURE (-5)` with a post-error `SSH_MSG_KEXINIT` algorithm probe, strictly disables legacy SHA-1/DSS algorithms unless explicitly confirmed per profile, and runs a full binary SFTP v3 backend over `ssh -s sftp` with exclusive askpass handling, `posix-rename`, `hardlink`, atomic `sudo` editing, and verified moves.
- **Interactive SFTP Conflict Cards, Linux SMB & AWS S3 Upgrades**: Adds non-blocking conflict resolution (`Overwrite`, `Skip`, `Keep renamed`, `If newer`) across OpenSSH SFTP, `libssh2` SFTP, and local transfers plus **Open terminal here**; enhances Linux SMB (`gio mount` & `mount.cifs` with IPv6 `-o ip=`, zeroized `tmpfs` credentials, FUSE/CIFS-safe file operations, named Commander endpoints) and AWS S3 (reordered Bucket/Endpoint fields, exact STS cleanup, decoupled proxy, `x-amz-bucket-region` auto-retry, validated `Range` resume, streaming upload progress, and virtualized keyboard-navigable object browser).

### Interface
- **Quick Add Connection to Group (`+` on Group Header)**: Adds an inline `+` button right after each group name in Saved Connections that opens the new-connection menu with the **Group** field (including nested subgroups) pre-filled for SSH, RDP, FTP/SFTP, SMB, NFS, AWS S3, VNC, and Serial/Telnet.
- **File Picker Tree Click & Nested Modal Fixes**: Moves the file picker background focus/context-menu interaction behind directory rows, file rows, sort headers, and scrollbars so clicking and double-clicking works reliably in both compact and standard file pickers, and fixes nested modal focus handoff across all dialogs.
- **Confirmations & Remembered Decisions Center & Settings Redesign**: Adds a unified **Settings → Confirmations and remembered decisions** page (searchable from Command Palette across all 6 languages) with a "Modified only" filter and one-click restore, redesigns the Settings menu with clean side submenus and single-line dynamic widths across all 6 languages (`75–175%` DPI), and surfaces **Trusted Certificates** directly in RDP/VNC/FTPS forms.
- **Tear-Off Session Windows & Unified Command Palette (`Ctrl+K` / `Ctrl+Shift+P`)**: Detach SSH, Local, Serial, Telnet, and RDP tabs into separate native windows with full keyboard capture, live detached RDP rendering/fullscreen, and isolated `SSH Explorer`/AI panels; search open/detached tabs, Quick Connect targets, saved connections, and commands from one palette.
- **Tab Management, Cold Tabs, Wave Launcher, Workspace Sets & Desktop UX**: Adds **Copy host address**, **Copy as `ssh` command**, **Close other / to the right**, `Ctrl+Shift+T` **Reopen closed tab** in Cold Tab mode, preserved scrollback across reconnects, 4-way wave launching holding `PROD` tabs cold, named **Workspace Sets** (`workspaces.json`), standardized right-click menus, full keyboard navigation across Saved Connections/Commander/SSH Explorer/Vault/S3/Tab Picker, RDP failure diagnostics with confirmed **Retry without NLA**, Image Viewer fullscreen navigation, VNC clipboard sync, and one-click vendor Serial presets (`9600 8N1` / `115200 8N1`, arbitrary baud `50..=4,000,000`).

### Updates & Platform
- **Modular Workspace Architecture**: Organizes internal UI foundations, optional AI integrations, native RDP stack, and standalone tools into dedicated Cargo workspace crates (`quasar-base`, `quasar-ai`, `quasar-rdp`, and `quasar-tools`) linked into the single `quasar-terminal` executable with unchanged external dependencies, saved profile compatibility, encrypted vault storage, and six-language localization.
- Synchronized with Windows `6.39.0.1` from the same source tree.

## 6.38.2.3

Reorganizes the application internals into a modular Cargo workspace for faster incremental builds while keeping full compatibility with existing profiles, encrypted vaults, and settings.

### Updates & Platform
- **Modular Workspace Architecture**: Splits internal UI foundations, optional AI integrations, native RDP stack, and standalone tools into dedicated workspace crates (`quasar-base`, `quasar-ai`, `quasar-rdp`, and `quasar-tools`) linked into the single `QUASAR.exe` executable with unchanged external dependencies, saved profile compatibility, encrypted vault storage, and six-language localization.
- Synchronized with Fedora `6.38.2-3.fc45` from the same source tree.

## 6.38.2-3.fc45

Reorganizes the application internals into a modular Cargo workspace for faster incremental builds while keeping full compatibility with existing profiles, encrypted vaults, and settings.

### Updates & Platform
- **Modular Workspace Architecture**: Splits internal UI foundations, optional AI integrations, native RDP stack, and standalone tools into dedicated workspace crates (`quasar-base`, `quasar-ai`, `quasar-rdp`, and `quasar-tools`) linked into the single `quasar-terminal` executable with unchanged external dependencies, saved profile compatibility, encrypted vault storage, and six-language localization.
- Synchronized with Windows `6.38.2.3` from the same source tree.

## 6.38.2.2

Fixes file and subdirectory tree clicking in all file picker dialogs and keeps parent connection dialogs visible behind nested pickers on Windows.

### Interface & Usability
- **File Picker Tree Click Fix Across All Dialogs**: Moves the file picker's background focus/context-menu interaction behind directory rows, file rows, sort headers, and scrollbars so clicking and double-clicking subdirectories and files works reliably in both compact (SSH Private Key, SSH Certificate, SSH Log Folder) and standard file pickers throughout the application.
- **Nested Modal Stack & Parent Visibility**: Prunes resumed modals from the suspended-modal stack and keeps non-topmost `owner_modal` parent dialogs (such as New SSH Connection) visible while disabled behind their child file picker on Windows.

## 6.38.2-2.fc45

Adds quick per-group connection creation in Saved Connections alongside file picker click/modality fixes and all 6.38.1 SSH/RDP improvements.

### Interface & Usability
- **File Picker Tree Click Fix Across All Dialogs**: Moves the file picker's background focus/context-menu interaction behind directory rows, file rows, sort headers, and scrollbars so clicking and double-clicking subdirectories and files works reliably in both compact (SSH Private Key, SSH Certificate, SSH Log Folder) and standard file pickers throughout the application.
- **Quick Add Connection to Group (`+` on Group Header)**: Adds an inline `+` icon button right after each group name in Saved Connections. Clicking it opens the new-connection menu and pre-fills the **Group** field with that group (including nested subgroups) for SSH, RDP, FTP/SFTP, SMB, NFS, AWS S3, VNC, and Serial/Telnet connections.
- **File Picker Modality Fix Across All Modal Dialogs**: Fixes nested modal focus claiming in `ui_dialogs` so file-open/save dialogs (such as SSH Private Key, SSH Certificate, Log Folder, Vault key/backup files, and import/export pickers) opened from modal windows immediately suspend their parent modal, remain fully clickable, and restore the parent modal on close.
- **Keyboard Layout Border Indicator on All Password & Vault Fields**: Highlights every masked password and Vault input field with a green border when the active keyboard layout is English and an orange border for any other layout.
- **SSH Changed Host Key Confirmation Pre-Filled**: Pre-fills the 6-character SHA-256 fingerprint suffix in changed SSH host-key dialogs so the **Trust** button is enabled by default while keeping mismatch validation intact.

## 6.38.2.1

Adds quick per-group connection creation in Saved Connections alongside all 6.38.1 SSH/RDP improvements.

### Interface & Usability
- **Quick Add Connection to Group (`+` on Group Header)**: Adds an inline `+` icon button right after each group name in Saved Connections. Clicking it opens the new-connection menu and pre-fills the **Group** field with that group (including nested subgroups) for SSH, RDP, FTP/SFTP, SMB, NFS, AWS S3, VNC, and Serial/Telnet connections.
- **File Picker Modality Fix Across All Modal Dialogs**: Fixes nested modal focus claiming in `ui_dialogs` so file-open/save dialogs (such as SSH Private Key, SSH Certificate, Log Folder, Vault key/backup files, and import/export pickers) opened from modal windows immediately suspend their parent modal, remain fully clickable, and restore the parent modal on close.
- **Keyboard Layout Border Indicator on All Password & Vault Fields**: Highlights every masked password and Vault input field with a green border when the active keyboard layout is English and an orange border for any other layout.
- **SSH Changed Host Key Confirmation Pre-Filled**: Pre-fills the 6-character SHA-256 fingerprint suffix in changed SSH host-key dialogs so the **Trust** button is enabled by default while keeping mismatch validation intact.

## 6.38.1-1.fc45

Refines SSH quick-menu activation and carries all recent RDP/SSH reliability fixes.

### Terminal & Usability
- **SSH Quick Menus (`Shift` / `Alt`) — 1-Second Hold + Fast Double-Tap**: Restores the default modifier hold delay to `1000 ms` (holding `Shift` for Passwords or `Alt` for Command History for 1 second opens the popup, while shorter presses behave as normal `Shift`/`Alt`) and adds instant double-tap activation — quickly tapping `Shift` twice opens the Passwords quick menu immediately, and quickly tapping `Alt` twice opens the Command History quick menu immediately (without triggering on `Shift+key` typing or `Alt+Shift` layout switches).

## 6.38.1.1

Refines SSH quick-menu activation and carries all recent RDP/SSH reliability fixes.

### Terminal & Usability
- **SSH Quick Menus (`Shift` / `Alt`) — 1-Second Hold + Fast Double-Tap**: Restores the default modifier hold delay to `1000 ms` (holding `Shift` for Passwords or `Alt` for Command History for 1 second opens the popup, while shorter presses behave as normal `Shift`/`Alt`) and adds instant double-tap activation — quickly tapping `Shift` twice opens the Passwords quick menu immediately, and quickly tapping `Alt` twice opens the Command History quick menu immediately (without triggering on `Shift+key` typing or `Alt+Shift` layout switches).

## 6.38.0.1

Major release introducing low-latency terminal rendering with interactive SSH input priority, instant `Shift`/`Alt` SSH quick submenus, keyboard-layout cursor color indication, a live selectable RDP connection log terminal, a global persistent SSH monitoring toggle, Smart Paste Guard, `PROD`/`STG`/`LAB` environment barriers, unified Command Palette (`Ctrl+K`) with Quick Connect, tear-off session windows, terminal output highlighting, `OSC 8` hyperlinks and `OSC 133` shell integration, staged `Run on N Hosts`, built-in `ZMODEM` and `ssh-copy-id`, full SFTP over OpenSSH, named Vault credentials and `known_hosts` manager, read-only Enterprise Policy mode, and the unified Confirmations & Remembered Decisions center.

### Performance
- **High-Throughput Terminal Rendering & Interactive SSH Priority**: Enables `TCP_NODELAY` on SSH sockets, wakes the SSH shell worker immediately on keystrokes and socket echo, yields background `/proc` and cross-OS monitoring during interactive typing, batches terminal cell backgrounds, box-drawing glyphs, and underlines into shared meshes, caches printable ASCII and repeated glyphs across colors, skips BiDi layout work on non-RTL screens, snaps smooth cursor movement on single typing steps, and sets `desired_maximum_frame_latency = 1` on Windows Direct3D 12.
- **Graphics Modes (`LowPower`, Direct3D 12 WARP `Software`, `HighPerformance`)**: Defaults to integrated `LowPower` graphics, routes `Software` mode on Windows through Direct3D 12 WARP with automatic Glow/OpenGL fallback so sessions run reliably without a discrete GPU, and compacts inactive terminal buffers on tab switches.
- **Minimalist Interface Mode**: Adds a **Minimalist interface** toggle alongside **Animation** in the setup wizard and Appearance settings, disabling animations, glows, and quasar backdrop motion, switching the update indicator to a calm static text label, and keeping `0` idle UI repaints.

### Terminal
- **Instant SSH Quick Menus (`Shift` / `Alt`)**: Pressing `Shift` (Passwords) or `Alt` (Command History) in a focused SSH terminal now opens the popup quick menu immediately by default (`0 ms` threshold; configurable from `0` to `1500 ms`). Typing a shifted/Alt key (such as capital letters or `Alt+F`) or switching keyboard layouts with `Alt+Shift` dismisses the popup without swallowing the terminal keystroke.
- **Keyboard Layout Cursor Indicator**: The terminal cursor renders in green when the active keyboard layout is English and switches to orange for any other keyboard layout, giving instant visual feedback before typing.
- **Terminal Output Highlighting & Rules Editor**: Adds 6 built-in presets (Errors, Warnings, Success, Network IPv4/IPv6/MAC, URLs/Paths, HTTP/ISO timestamps) and a native Rules Editor with custom regex patterns, per-row viewport caching, non-blocking JSON export/import, automatic disable on `alternate screen`, and preservation of native ANSI colors.
- **Clickable `OSC 8` Hyperlinks & `OSC 133` Shell Integration**: Adds sparse per-row `OSC 8` hyperlink tracking with scheme blocking, domain-spoofing protection, and in-app protocol URI opening; adds `OSC 133` Bash/Zsh/Fish hooks with `$?` preservation, `Ctrl+Shift+PageUp`/`PageDown` prompt navigation, error gutter markers, block folding, and one-click **Copy last command output**.
- **Built-in `ZMODEM` (`sz` / `rz`) Transfers**: Adds a pure-Rust in-band `ZMODEM` engine across SSH, Serial, and Telnet with automatic raw stream handling, strict filename sanitization, non-overwriting `.part` staging, two-step `PROD` confirmation, ConPTY safety protection on Windows, and clean `Ctrl+X` cancellation.
- **Session Auto-Logging & HTML/TXT Export**: Adds per-profile and global auto-logging with path templates, `Plain` and `Raw` modes, ISO-8601 timestamps, size-based line-boundary rotation, loud error banners with optional input locking across SSH/Serial/Telnet/Local/WinRM, and instant CSP-protected HTML or plain TXT export.

### New Features
- **Global SSH Monitoring Toggle & Compact Status Bar**: Adds a single persistent **Monitoring** checkbox directly in the compact SSH terminal status bar (and in **Settings → Confirmations and remembered decisions**). Disabling it hides all monitoring labels/charts across every SSH session and stops background server metric polling.
- **RDP Live Connection Log Terminal**: Replaces the connecting animation during RDP session establishment with a dark monospace connection log terminal detailing endpoint, account, route/gateway/proxy/SSH tunnel, TLS certificate verification, security protocol, authentication, logon, and channels (without logging secrets). Automatically switches to the remote desktop once ready and keeps the selectable, copyable log open on failure.
- **Run on N Hosts with Canary & Diff**: Runs non-interactive SSH commands across selected profiles or groups through a staged pipeline (`Non-PROD Canary`, `Non-PROD Batch`, explicit `PROD` confirmation, `PROD Canary`, and `PROD Batch`) with `ProxyJump`/agent/Vault support, stop-on-error and 3-auth-failure lockout protection, identical-output grouping with line-by-line diff, redacted audit logs, and off-UI-thread JSON/TSV/XLSX export.
- **Built-in `ssh-copy-id` Public Key Deployment**: Deploys verified `ssh-key` public keys from the Key Generator, saved SSH cards, or active SSH tabs (including Quick Connect and `ProxyJump`) over `stdin` without shell variable interpolation, enforcing `0700`/`0600` permissions, duplicate checks, SELinux context restore, and one-click profile key binding.
- **External Session Importers & Full OpenSSH Config**: Adds read-only import parsers with protocol preview for `.mxtsessions`/`.moba` INI bundles, `.reg` registry and Unix session directories, XXE-hardened XML/INI trees, and full OpenSSH `config` (`Include` globs, `ProxyJump` aliases, `ProxyCommand`, and `Match host`).

### Security
- **Smart Paste Guard & Unified Clipboard Input**: Intercepts multi-line pastes (all 8 break types), single trailing line breaks on `PROD` sessions, and hidden C0/C1, zero-width, and Bidi-override characters across `Ctrl+Shift+V`, `Shift+Insert`, mouse paste, history popups, compatibility line mode, macros, and `Broadcast` with **Paste**, **Paste without line breaks**, and **Cancel** actions; unifies `Ctrl+Shift+C`/`Ctrl+Insert` copying and adds configurable `Copy on select` and mouse paste modes.
- **Environment Labels (`PROD` / `STG` / `LAB`) & Production Barriers**: Adds built-in and custom environment labels (`environments.json`) across SSH, RDP, VNC, FTP/SFTP, and Serial/Telnet profiles with distinct shape badges, a `2pt` crimson top stripe on active and detached `PROD` tabs, default `Broadcast` exclusion for `PROD`, and `[PROD]` banners blocking `Enter` repeats on close, delete, and `sudo` save dialogs.
- **Named Vault Credentials & `known_hosts` Manager**: Adds reusable named credentials in the encrypted Vault with host-pattern scoping (including `[IPv6]:port` and FQDN), plaintext-protocol protection, automatic `AuthFailed` rejection tracking, and inclusion in encrypted backups; adds a native **Known Hosts** manager covering QUASAR and `~/.ssh/known_hosts` (hashed `|1|` lookup, `@revoked` blocking, atomic `.bak` removal) plus a 6-character SHA-256 fingerprint hard stop on changed host keys.
- **Organization Policy Mode (Read-Only System Policy)**: Adds system-managed policy enforcement via `HKLM\SOFTWARE\Policies\QZARTEC\QUASAR` and ACL-verified `%ProgramData%\QZARTEC\QUASAR\policy.json` (`ssh-only` and `airgapped` presets, fail-closed validation, ADMX/ADML templates, and PowerShell setup script).

### SSH & Files
- **SSH KEX Diagnostics & Full OpenSSH SFTP (`ssh -s sftp`)**: Adds automatic retry and OpenSSH fallback on `LIBSSH2_ERROR_KEX_FAILURE (-5)` with a post-error `SSH_MSG_KEXINIT` algorithm probe, strictly disables legacy SHA-1/DSS algorithms unless explicitly confirmed per profile, and runs a full binary SFTP v3 backend over `ssh -s sftp` with hardened `SSH_ASKPASS`, `posix-rename`, `hardlink`, atomic `sudo` editing, and verified moves.
- **Interactive SFTP Conflict Cards, SMB & AWS S3 Upgrades**: Adds non-blocking conflict resolution (`Overwrite`, `Skip`, `Keep renamed`, `If newer`) across OpenSSH SFTP, `libssh2` SFTP, and local transfers plus **Open terminal here**; enhances SMB/network shares (safe lease replacement, explicit Disconnect, cancellable TCP `:445` preflight, UNC/URI parsing, named Commander endpoints) and AWS S3 (reordered Bucket/Endpoint fields, exact STS cleanup, decoupled proxy, `x-amz-bucket-region` auto-retry, validated `Range` resume, streaming upload progress, and virtualized keyboard-navigable object browser).

### Interface
- **Confirmations & Remembered Decisions Center & Settings Redesign**: Adds a unified **Settings → Confirmations and remembered decisions** page (searchable from Command Palette across all 6 languages) with a "Modified only" filter and one-click restore, redesigns the Settings menu with clean side submenus and single-line dynamic widths across all 6 languages (`75–175%` DPI), and surfaces **Trusted Certificates** directly in RDP/VNC/FTPS forms.
- **Tear-Off Session Windows & Unified Command Palette (`Ctrl+K` / `Ctrl+Shift+P`)**: Detach SSH, Local, Serial, Telnet, and RDP tabs into separate native windows with full keyboard capture, live detached RDP rendering/fullscreen, and isolated `SSH Explorer`/AI panels; search open/detached tabs, Quick Connect targets, saved connections, and commands from one palette.
- **Tab Management, Cold Tabs, Wave Launcher & Workspace Sets**: Adds **Copy host address**, **Copy as `ssh` command**, **Close other / to the right**, `Ctrl+Shift+T` **Reopen closed tab** in Cold Tab mode, preserved scrollback across reconnects, 4-way wave launching holding `PROD` tabs cold, and named **Workspace Sets** (`workspaces.json`).
- **Desktop UX, Shortcuts & RDP Diagnostics**: Standardizes right-click menus and masked-password clipboard protection, adds full keyboard navigation across Saved Connections/Commander/SSH Explorer/Vault/S3/Tab Picker, classifies RDP failures with confirmed **Retry without NLA** (excluding `Restricted Admin` and `RDCleanPath`), adds Image Viewer fullscreen navigation, VNC clipboard sync, Win32 native maximize-button window tiling (`HTMAXBUTTON`), and Serial presets with native Windows Overlapped COM I/O.
- **RDP TLS 1.2 Compatibility Fallback**: Automatically retries direct RDP TLS upgrades with OpenSSL TLS 1.2 compatibility cipher suites when Windows Schannel or corporate firewalls reset modern TLS 1.3 / AEAD-only handshakes (`Connection reset by peer`), while preserving strict certificate validation and trusted-certificate prompts.
- **Real RDP & SSH Connection Tests, RDP Ping Indicators, Password Layout Border & SSH Vault Save Prompt**: Upgrades **Test connection** in both RDP and SSH connection cards to perform real authenticated connections and cleanly disconnect on success, adds reachability ping markers to saved RDP cards in Saved Connections, colors password input borders green for English layout and orange for non-English layouts, prompts to save manually entered SSH passwords (including keyboard-interactive logins) in the Vault upon successful connection, and stops automatic SSH reconnect loops when the user cancels the authentication prompt.
- Synchronized with Fedora `6.38.0-1.fc45` from the same source tree.

## 6.38.0-1.fc45

Major release introducing low-latency terminal rendering with interactive SSH input priority, instant `Shift`/`Alt` SSH quick submenus, keyboard-layout cursor color indication (GNOME Wayland & X11), a live selectable RDP connection log terminal, a global persistent SSH monitoring toggle, Smart Paste Guard, `PROD`/`STG`/`LAB` environment barriers, unified Command Palette (`Ctrl+K`) with Quick Connect, tear-off session windows, terminal output highlighting, `OSC 8` hyperlinks and `OSC 133` shell integration, staged `Run on N Hosts`, built-in `ZMODEM` and `ssh-copy-id`, full SFTP over OpenSSH, named Vault credentials and `known_hosts` manager, read-only Linux Enterprise Policy mode, and the unified Confirmations & Remembered Decisions center.

### Performance
- **High-Throughput Terminal Rendering & Interactive SSH Priority**: Enables `TCP_NODELAY` on SSH sockets, wakes the SSH shell worker immediately via `poll()` on keystrokes and socket echo, yields background `/proc` and cross-OS monitoring during interactive typing, batches terminal cell backgrounds, box-drawing glyphs, and underlines into shared meshes, caches printable ASCII and repeated glyphs across colors, skips BiDi layout work on non-RTL screens, and snaps smooth cursor movement on single typing steps.
- **Graphics Modes & Minimalist Interface**: Adds `LowPower`, `Software` (OpenGL/Glow fallback), and `HighPerformance` graphics modes, compacts inactive terminal buffers on tab switches, and adds a **Minimalist interface** toggle disabling animations, glows, and quasar backdrop motion with `0` idle UI repaints.

### Terminal
- **Instant SSH Quick Menus (`Shift` / `Alt`)**: Pressing `Shift` (Passwords) or `Alt` (Command History) in a focused SSH terminal now opens the popup quick menu immediately by default (`0 ms` threshold; configurable from `0` to `1500 ms`). Typing a shifted/Alt key (such as capital letters or `Alt+F`) or switching keyboard layouts with `Alt+Shift` dismisses the popup without swallowing the terminal keystroke.
- **Keyboard Layout Cursor Indicator**: The terminal cursor renders in green when the active keyboard layout is English and switches to orange for any other keyboard layout, using non-blocking GNOME Wayland (`gsettings`) and X11 (`XkbGetState`) layout tracking.
- **Terminal Output Highlighting & Rules Editor**: Adds 6 built-in presets (Errors, Warnings, Success, Network IPv4/IPv6/MAC, URLs/Paths, HTTP/ISO timestamps) and a native Rules Editor with custom regex patterns, per-row viewport caching, non-blocking JSON export/import, automatic disable on `alternate screen`, and preservation of native ANSI colors.
- **Clickable `OSC 8` Hyperlinks & `OSC 133` Shell Integration**: Adds sparse per-row `OSC 8` hyperlink tracking with scheme blocking, domain-spoofing protection, and in-app protocol URI opening; adds `OSC 133` Bash/Zsh/Fish hooks with `$?` preservation, `Ctrl+Shift+PageUp`/`PageDown` prompt navigation, error gutter markers, block folding, and one-click **Copy last command output**.
- **Built-in `ZMODEM` (`sz` / `rz`) Transfers**: Adds a pure-Rust in-band `ZMODEM` engine across SSH, Serial, and Telnet with automatic raw stream handling, strict filename sanitization, non-overwriting `.part` staging, two-step `PROD` confirmation, and clean `Ctrl+X` cancellation.
- **Session Auto-Logging & HTML/TXT Export**: Adds per-profile and global auto-logging with path templates, `Plain` and `Raw` modes, ISO-8601 timestamps, size-based line-boundary rotation, loud error banners with optional input locking across SSH/Serial/Telnet/Local, and instant CSP-protected HTML or plain TXT export.

### New Features
- **Global SSH Monitoring Toggle & Compact Status Bar**: Adds a single persistent **Monitoring** checkbox directly in the compact SSH terminal status bar (and in **Settings → Confirmations and remembered decisions**). Disabling it hides all monitoring labels/charts across every SSH session and stops background server metric polling.
- **RDP Live Connection Log Terminal**: Replaces the connecting animation during RDP session establishment with a dark monospace connection log terminal detailing endpoint, account, route/gateway/proxy/SSH tunnel, TLS certificate verification, security protocol, authentication, logon, and channels (without logging secrets). Automatically switches to the remote desktop once ready and keeps the selectable, copyable log open on failure.
- **Run on N Hosts with Canary & Diff**: Runs non-interactive SSH commands across selected profiles or groups through a staged pipeline (`Non-PROD Canary`, `Non-PROD Batch`, explicit `PROD` confirmation, `PROD Canary`, and `PROD Batch`) with `ProxyJump`/agent/Vault support, stop-on-error and 3-auth-failure lockout protection, identical-output grouping with line-by-line diff, redacted audit logs, and off-UI-thread JSON/TSV/XLSX export.
- **Built-in `ssh-copy-id` Public Key Deployment**: Deploys verified `ssh-key` public keys from the Key Generator, saved SSH cards, or active SSH tabs (including Quick Connect and `ProxyJump`) over `stdin` without shell variable interpolation, enforcing `0700`/`0600` permissions, duplicate checks, SELinux context restore, and one-click profile key binding.
- **External Session Importers & Full OpenSSH Config**: Adds read-only import parsers with protocol preview for `.mxtsessions`/`.moba` INI bundles, `.reg` registry and Unix session directories, XXE-hardened XML/INI trees, and full OpenSSH `config` (`Include` globs, `ProxyJump` aliases, `ProxyCommand`, and `Match host`).

### Security
- **Smart Paste Guard & Unified Clipboard Input**: Intercepts multi-line pastes (all 8 break types), single trailing line breaks on `PROD` sessions, and hidden C0/C1, zero-width, and Bidi-override characters across `Ctrl+Shift+V`, `Shift+Insert`, mouse paste, history popups, compatibility line mode, macros, and `Broadcast` with **Paste**, **Paste without line breaks**, and **Cancel** actions; unifies `Ctrl+Shift+C`/`Ctrl+Insert` copying and adds configurable `Copy on select` and mouse paste modes.
- **Environment Labels (`PROD` / `STG` / `LAB`) & Production Barriers**: Adds built-in and custom environment labels (`environments.json`) across SSH, RDP, VNC, FTP/SFTP, and Serial/Telnet profiles with distinct shape badges, a `2pt` crimson top stripe on active and detached `PROD` tabs, default `Broadcast` exclusion for `PROD`, and `[PROD]` banners blocking `Enter` repeats on close, delete, and `sudo` save dialogs.
- **Named Vault Credentials & `known_hosts` Manager**: Adds reusable named credentials in the encrypted Vault with host-pattern scoping (including `[IPv6]:port` and FQDN), plaintext-protocol protection, automatic `AuthFailed` rejection tracking, and inclusion in encrypted backups; adds a native **Known Hosts** manager covering QUASAR and `~/.ssh/known_hosts` (hashed `|1|` lookup, `@revoked` blocking, atomic `.bak` removal) plus a 6-character SHA-256 fingerprint hard stop on changed host keys.
- **Organization Policy Mode (Read-Only Linux System Policy)**: Adds root-owned `/etc/quasar-terminal/policy.json` (`uid == 0`, `(mode & 0o022) == 0`) support (`ssh-only` and `airgapped` presets, fail-closed validation, and `install-policy.sh`).

### SSH & Files
- **SSH KEX Diagnostics & Full OpenSSH SFTP (`ssh -s sftp`)**: Adds automatic retry and OpenSSH fallback on `LIBSSH2_ERROR_KEX_FAILURE (-5)` with a post-error `SSH_MSG_KEXINIT` algorithm probe, strictly disables legacy SHA-1/DSS algorithms unless explicitly confirmed per profile, and runs a full binary SFTP v3 backend over `ssh -s sftp` with exclusive askpass handling, `posix-rename`, `hardlink`, atomic `sudo` editing, and verified moves.
- **Interactive SFTP Conflict Cards, Linux SMB & AWS S3 Upgrades**: Adds non-blocking conflict resolution (`Overwrite`, `Skip`, `Keep renamed`, `If newer`) across OpenSSH SFTP, `libssh2` SFTP, and local transfers plus **Open terminal here**; enhances Linux SMB (`gio mount` & `mount.cifs` with IPv6 `-o ip=`, zeroized `tmpfs` credentials, FUSE/CIFS-safe file operations, named Commander endpoints) and AWS S3 (reordered Bucket/Endpoint fields, exact STS cleanup, decoupled proxy, `x-amz-bucket-region` auto-retry, validated `Range` resume, streaming upload progress, and virtualized keyboard-navigable object browser).

### Interface
- **Confirmations & Remembered Decisions Center & Settings Redesign**: Adds a unified **Settings → Confirmations and remembered decisions** page (searchable from Command Palette across all 6 languages) with a "Modified only" filter and one-click restore, redesigns the Settings menu with clean side submenus and single-line dynamic widths across all 6 languages (`75–175%` DPI), and surfaces **Trusted Certificates** directly in RDP/VNC/FTPS forms.
- **Tear-Off Session Windows & Unified Command Palette (`Ctrl+K` / `Ctrl+Shift+P`)**: Detach SSH, Local, Serial, Telnet, and RDP tabs into separate native windows with full keyboard capture, live detached RDP rendering/fullscreen, and isolated `SSH Explorer`/AI panels; search open/detached tabs, Quick Connect targets, saved connections, and commands from one palette.
- **Tab Management, Cold Tabs, Wave Launcher & Workspace Sets**: Adds **Copy host address**, **Copy as `ssh` command**, **Close other / to the right**, `Ctrl+Shift+T` **Reopen closed tab** in Cold Tab mode, preserved scrollback across reconnects, 4-way wave launching holding `PROD` tabs cold, and named **Workspace Sets** (`workspaces.json`).
- **Desktop UX, Shortcuts, Serial Presets & RDP Diagnostics**: Standardizes right-click menus and masked-password clipboard protection, adds full keyboard navigation across Saved Connections/Commander/SSH Explorer/Vault/S3/Tab Picker, classifies RDP failures with confirmed **Retry without NLA** (excluding `Restricted Admin` and `RDCleanPath`), adds Image Viewer fullscreen navigation, VNC clipboard sync, and one-click vendor Serial presets (`9600 8N1` / `115200 8N1`, arbitrary baud `50..=4,000,000`).
- **RDP TLS 1.2 Compatibility Fallback**: Automatically retries direct RDP TLS upgrades with OpenSSL TLS 1.2 compatibility cipher suites when Windows Schannel or corporate firewalls reset modern TLS 1.3 / AEAD-only handshakes (`Connection reset by peer` / `os error 104`), while preserving strict certificate validation and trusted-certificate prompts.
- **Real RDP & SSH Connection Tests, RDP Ping Indicators, Password Layout Border & SSH Vault Save Prompt**: Upgrades **Test connection** in both RDP and SSH connection cards to perform real authenticated connections and cleanly disconnect on success, adds reachability ping markers to saved RDP cards in Saved Connections, colors password input borders green for English layout and orange for non-English layouts, prompts to save manually entered SSH passwords (including keyboard-interactive logins) in the Vault upon successful connection, and stops automatic SSH reconnect loops when the user cancels the authentication prompt.
- Synchronized with Windows `6.38.0.1` from the same source tree.

## 6.37.8.1

Improves interactive SSH workflow speed and keyboard layout visibility in the terminal.

### Interface & Usability
- **Instant SSH Quick Menus (`Shift` / `Alt`)**: Pressing `Shift` (Passwords) or `Alt` (Command History) in a focused SSH terminal now opens the popup quick menu immediately by default (`0 ms` threshold; existing untouched `500 ms` profiles migrate automatically while custom hold delays remain configurable from `0` to `1500 ms`). Typing a shifted/Alt key (such as capital letters or `Alt+F`) or switching keyboard layouts with `Alt+Shift` dismisses the popup without swallowing the terminal keystroke.
- **Keyboard Layout Cursor Indicator**: The terminal cursor now renders in green when the active keyboard layout is English and switches to orange for any other keyboard layout, giving instant visual feedback before typing.
- Synchronized with Fedora `6.37.8-1.fc45` from the same source tree.

## 6.37.8-1.fc45

Improves interactive SSH workflow speed and keyboard layout visibility in the terminal.

### Interface & Usability
- **Instant SSH Quick Menus (`Shift` / `Alt`)**: Pressing `Shift` (Passwords) or `Alt` (Command History) in a focused SSH terminal now opens the popup quick menu immediately by default (`0 ms` threshold; existing untouched `500 ms` profiles migrate automatically while custom hold delays remain configurable from `0` to `1500 ms`). Typing a shifted/Alt key (such as capital letters or `Alt+F`) or switching keyboard layouts with `Alt+Shift` dismisses the popup without swallowing the terminal keystroke.
- **Keyboard Layout Cursor Indicator**: The terminal cursor now renders in green when the active keyboard layout is English and switches to orange for any other keyboard layout (with native GNOME Wayland and X11 keyboard layout tracking).
- Synchronized with Windows `6.37.8.1` from the same source tree.

## 6.37.7.1

Version bump and synchronized cross-platform release bundling low-latency terminal rendering, interactive SSH input priority, the live selectable RDP connection log terminal, the global persistent SSH server monitoring toggle, the unified **Confirmations and Remembered Decisions** center, and single-line grouped menus across all six languages.

### New Features
- **Global SSH Monitoring Toggle**: Single persistent **Monitoring** checkbox in the SSH terminal status bar (before metrics) and in **Settings → Confirmations and remembered decisions** (searchable from Command Palette across all six languages). Enabled by default; disabling it hides all monitoring values and labels across every SSH session and stops background server metric polling (`/proc` SFTP polling, cross-OS monitor exec probes, and shell prompt metric hooks).
- **RDP Live Connection Log Terminal**: Replaces the connecting animation during RDP session establishment with a monospace terminal-style connection log showing real-time connection details (endpoint, account, route/gateway/proxy/SSH tunnel, TLS certificate verification, security protocol, authentication, logon, and virtual channels without logging secrets). Switches automatically to the remote desktop once ready and keeps the selectable, copyable log view open on failure.

### Interface
- **Compact SSH Status Bar**: Removes the redundant server endpoint and hostname prefix from the SSH terminal status bar so IP, current directory, **Monitoring** checkbox, and live CPU/load/memory/disk/uptime metrics fit cleanly on one line across all six languages and `75–175%` DPI.

### Performance & Bug Fixes
- **High-Throughput Terminal Rendering & Interactive SSH Priority**: Batches terminal cell backgrounds, box-drawing glyphs, and underlines into shared meshes, eliminates per-cell GPU clip splits for in-bounds glyphs, caches printable ASCII and repeated glyphs across colors, skips BiDi layout work on non-RTL screens, snaps smooth cursor movement on single-character typing steps while keeping blinking cursors solid during typing, sets `desired_maximum_frame_latency = 1` on Windows DX12, avoids continuous idle repaints unless a PTY drain budget is exhausted, defers context-menu scans until a menu is open, and defers background SSH `/proc` and cross-OS monitoring while interactive typing is active.
- Synchronized with Fedora `6.37.7-1.fc45` from the same source tree.

## 6.37.7-1.fc45

Version bump and synchronized cross-platform release bundling low-latency terminal rendering, interactive SSH input priority, the live selectable RDP connection log terminal, the global persistent SSH server monitoring toggle, the unified **Confirmations and Remembered Decisions** center, and single-line grouped menus across all six languages.

### New Features
- **Global SSH Monitoring Toggle**: Single persistent **Monitoring** checkbox in the SSH terminal status bar (before metrics) and in **Settings → Confirmations and remembered decisions** (searchable from Command Palette across all six languages). Enabled by default; disabling it hides all monitoring values and labels across every SSH session and stops background server metric polling (`/proc` SFTP polling, cross-OS monitor exec probes, and shell prompt metric hooks).
- **RDP Live Connection Log Terminal**: Replaces the connecting animation during RDP session establishment with a monospace terminal-style connection log showing real-time connection details (endpoint, account, route/gateway/proxy/SSH tunnel, TLS certificate verification, security protocol, authentication, logon, and virtual channels without logging secrets). Switches automatically to the remote desktop once ready and keeps the selectable, copyable log view open on failure.

### Interface
- **Compact SSH Status Bar**: Removes the redundant server endpoint and hostname prefix from the SSH terminal status bar so IP, current directory, **Monitoring** checkbox, and live CPU/load/memory/disk/uptime metrics fit cleanly on one line across all six languages and `75–175%` DPI.

### Performance & Bug Fixes
- **High-Throughput Terminal Rendering & Interactive SSH Priority**: Enables `TCP_NODELAY` on SSH connections, uses immediate socket + wake readiness (`poll`), yields background `/proc` and cross-OS monitoring during interactive typing, batches terminal cell backgrounds, box-drawing glyphs, and underlines into shared meshes, eliminates per-cell clip splits for in-bounds glyphs, caches ASCII and repeated glyphs across colors, skips BiDi work on non-RTL screens, and snaps smooth cursor movement on single-character typing steps.
- Synchronized with Windows `6.37.7.1` from the same source tree.

## 6.37.6.5

Dramatically improves terminal typing responsiveness across local and SSH sessions, and adds a persisted global toggle to show or hide SSH server monitoring while stopping background server metric polling when disabled.

### New Features
- **Global SSH Monitoring Toggle**: Adds a single persistent **Monitoring** checkbox directly in the SSH terminal status bar (before the metrics block) and in **Settings → Confirmations and remembered decisions** (searchable from Command Palette across all six languages). Enabled by default; disabling it hides all monitoring values and labels across every SSH session and stops background server metric polling (`/proc` SFTP polling, cross-OS monitor exec probes, and shell prompt metric hooks).

### Interface
- **Compact SSH Status Bar**: Removes the redundant server endpoint and hostname prefix from the SSH terminal status bar so the IP, current directory, **Monitoring** checkbox, and live CPU/load/memory/disk/uptime metrics fit cleanly on a single line across all six languages and `75–175%` DPI.

### Performance & Bug Fixes
- **High-Throughput Terminal Rendering & Instant Typing Feedback**: Batches terminal cell backgrounds, box-drawing glyphs, and underlines into shared meshes, eliminates per-cell GPU clip state splits for in-bounds glyphs, caches printable ASCII and repeated glyphs across colors, skips BiDi layout work when no RTL characters are present, snaps smooth cursor movement on single-character typing steps while keeping blinking cursors solid during typing, sets `desired_maximum_frame_latency = 1` on Windows DX12, avoids continuous idle repaints unless a PTY drain budget is exhausted, and defers context-menu scans until a menu is open.
- **Interactive SSH Echo Priority**: Defers background `/proc` and cross-OS monitoring work whenever interactive SSH input is active or recently typed, yielding between `/proc` reads so keyboard echo stays responsive even under load.
- Synchronized with Fedora `6.37.6-1.fc45` from the same source tree.

## 6.37.6.4

Eliminates SSH interactive typing latency and replaces the RDP connecting animation with a live, selectable, copyable terminal-style connection log.

### Interface
- **RDP Live Connection Log Terminal**: Replaces the connecting animation during RDP session establishment with a monospace terminal-style connection log showing real-time connection details (target endpoint, account, route/gateway/proxy/SSH tunnel, TLS certificate verification, negotiated security protocol, authentication, logon, virtual channels, and full diagnostics without logging secrets). Switches automatically to the remote desktop once the surface is ready, and keeps the log view open on failure with full mouse selection, keyboard copy (`Ctrl+C`), context menu copy, and a **Copy all** button.

### Bug Fixes
- **Low-Latency SSH Terminal Input**: Enables `TCP_NODELAY` on SSH TCP connections, replaces timer-quantized polling in the SSH workspace worker with immediate socket + loopback wake readiness (`select`/`poll`) wired directly to terminal input and controls, drains and writes queued keystrokes per cycle without stranding pending input, and defers background `/proc` metrics, cross-OS monitor probes, and keepalive probes while the user is actively typing.

## 6.37.6.3

Introduces the unified **Confirmations and Remembered Decisions** settings center, a compact submenu redesign of the Settings gear menu, prominent route-aware certificate revocation for RDP/VNC/FTPS, three-mode terminal paste protection, and comprehensive reliability fixes across tabs, automation, file panels, S3, SMB/NFS, Image Viewer, and VNC.

### New Features
- **Confirmations and Remembered Decisions Center**: Adds a dedicated **Settings → Confirmations and Remembered Decisions** window (searchable from Command Palette across all six languages) with a **Modified only** filter, explicit scope indicators, an itemized **Restore standard prompts** preview modal, and reversible controls for application close, live tab close, paste newline policy, transfer batch conflicts, unsynced external edits, AI permissions, trusted keys/certificates, update reminders, Vault persistence, and per-connection zoom/window layout resets.
- **Selective Certificate Trust & AI Permission Controls**: Exposes route-aware `(host, port, route)` certificate inspection and confirmed single-entry revocation directly inside RDP, VNC, and FTPS editors, saved connection card menus, and Settings; adds per-scope and per-action AI permission reset without initiating network requests.
- **Native Image Viewer Fullscreen & Image Copy**: Separates **Open original** from native **Fullscreen (`F11`)** with layered `Escape` exit, and adds **Copy image** (`Ctrl+C`) alongside **Copy path** (`Ctrl+Shift+C`).

### Interface
- **Grouped Settings Submenus**: Reorganizes the sidebar Settings menu into four compact submenus (**Security and access**, **Network and protocols**, **Terminal tools**, and **Data and diagnostics**) alongside top-level **Language**, **Appearance**, **Confirmations and Remembered Decisions**, **AI Assistant**, and **Check for Updates**.
- **Explicit VNC Paste Mode & Broadcast PROD Exclusion**: Replaces the ambiguous VNC clipboard toggle with **VNC paste method** (`Remote clipboard + Ctrl+V` vs `Type as keystrokes`) plus a manual **Copy from remote computer** button; adds a one-click **Exclude PROD** button next to active broadcast status and keeps ended-tab reconnection available after dismissing the bottom banner.

### Bug Fixes
- **Three-Mode Paste Guard & Single-Line Multiline Picker**: Confirms single trailing newlines by default, keeps dangerous command patterns non-bypassable, offers three explicit transforms (**Paste as is**, **Paste without trailing line break**, **Collapse into one line**) with exact previews, and opens a line-choice modal (with masked `Zeroizing` handling for secrets) instead of silently gluing multiline pastes in single-line inputs.
- **Exact Keyboard Routing & Virtualized List Scrolling**: Handles native `Copy`/`Cut`/`Paste` adapter events and empty-clipboard internal file paste in Commander, SSH Explorer, File Picker, and Image Viewer; separates `Alt+Enter` (permissions) from `Enter`, `Ctrl+PageUp/PageDown` (tabs) from `Ctrl+Shift+PageUp/PageDown` (`OSC 133` prompt jumps), and `Backspace` type-ahead expiry with a visible search badge; fixes off-screen keyboard scrolling in AWS S3 and Compare virtual lists.
- **Automation Target Binding, Output Triggers & MultiSplit Persistence**: Binds Snippets, Host Tools, and Port Forwards explicitly to a visible target tab with safe lockouts on close; preserves `enabled` flags, enforces the 128-rule trigger cap with overflow retention, and protects corrupt trigger and `workspaces.json` files with backup/recovery; resolves `Run on N Hosts` variables per target with diff previews, freezes snippet UUID/timestamp snapshots across repaints, and persists 2/3/4-pane `MultiSplit` layouts.
- **External Edit Safety, S3 Transfers, SMB/NFS & VNC Stability**: Distinguishes missing, modified, unchanged, and failed-check remote files during external edits with `SSH_FXF_EXCL` exclusive recreate, persistent unsynced retry queues, and atomic staged server reload; guards S3 folder creation with `If-None-Match: *`, splits batch overwrite **Skip file** vs **Cancel remaining**, validates full `Content-Range` and `ETag` on download resume, isolates profile test results in S3 and SMB/NFS, and prevents VNC type-text requests from hijacking later local pastes.
- Synchronized with Fedora `6.37.6-1.fc45` from the same source tree.

## 6.37.6-1.fc45

Introduces the unified **Confirmations and Remembered Decisions** settings center, a compact submenu redesign of the Settings gear menu, prominent route-aware certificate revocation for RDP/VNC/FTPS, a live selectable RDP connection log terminal, a global SSH server monitoring toggle, low-latency terminal rendering and SSH input, three-mode terminal paste protection, and comprehensive reliability fixes across tabs, automation, file panels, S3, SMB/NFS, Image Viewer, and VNC.

### New Features
- **Confirmations and Remembered Decisions Center**: Adds a dedicated **Settings → Confirmations and Remembered Decisions** window (searchable from Command Palette across all six languages) with a **Modified only** filter, explicit scope indicators, an itemized **Restore standard prompts** preview modal, and reversible controls for application close, live tab close, paste newline policy, SSH server monitoring, transfer batch conflicts, unsynced external edits, AI permissions, trusted keys/certificates, update reminders, Vault persistence, and per-connection zoom/window layout resets.
- **Global SSH Monitoring Toggle**: Adds a single persistent **Monitoring** checkbox in the SSH terminal status bar and in **Confirmations and Remembered Decisions**. Enabled by default; disabling it hides all monitoring values and labels across every SSH session and stops background server metric polling (`/proc` SFTP polling, cross-OS monitor exec probes, and shell prompt metric hooks).
- **Selective Certificate Trust & AI Permission Controls**: Exposes route-aware `(host, port, route)` certificate inspection and confirmed single-entry revocation directly inside RDP, VNC, and FTPS editors, saved connection card menus, and Settings; adds per-scope and per-action AI permission reset without initiating network requests.
- **Native Image Viewer Fullscreen & Image Copy**: Separates **Open original** from native **Fullscreen (`F11`)** with layered `Escape` exit, and adds **Copy image** (`Ctrl+C`, via `wl-copy`/`xclip` on Linux) alongside **Copy path** (`Ctrl+Shift+C`).

### Interface
- **RDP Live Connection Log Terminal**: Replaces the connecting animation during RDP session establishment with a monospace terminal-style connection log showing real-time connection details (endpoint, account, route/gateway/proxy/SSH tunnel, TLS certificate verification, security protocol, authentication, logon, and virtual channels without logging secrets). Switches automatically to the remote desktop once ready and keeps the selectable, copyable log view open on failure.
- **Compact SSH Status Bar**: Removes the redundant server endpoint and hostname prefix from the SSH terminal status bar so the IP, current directory, **Monitoring** checkbox, and live CPU/load/memory/disk/uptime metrics fit cleanly across all six languages and `75–175%` DPI.
- **Grouped Settings Submenus**: Reorganizes the sidebar Settings menu into four compact submenus (**Security and access**, **Network and protocols**, **Terminal tools**, and **Data and diagnostics**) alongside top-level **Language**, **Appearance**, **Confirmations and Remembered Decisions**, **AI Assistant**, and **Check for Updates**.
- **Explicit VNC Paste Mode & Broadcast PROD Exclusion**: Replaces the ambiguous VNC clipboard toggle with **VNC paste method** (`Remote clipboard + Ctrl+V` vs `Type as keystrokes`) plus a manual **Copy from remote computer** button; adds a one-click **Exclude PROD** button next to active broadcast status and keeps ended-tab reconnection available after dismissing the bottom banner.

### Performance & Bug Fixes
- **Low-Latency Terminal Rendering & SSH Input**: Enables `TCP_NODELAY` on SSH connections, replaces timer-quantized SSH polling with immediate socket + wake readiness (`poll`), yields background `/proc` and cross-OS monitoring during interactive typing, batches terminal cell backgrounds, box-drawing glyphs, and underlines into shared meshes, eliminates per-cell clip splits for in-bounds glyphs, caches ASCII and repeated glyphs across colors, skips BiDi work on non-RTL screens, and snaps smooth cursor movement on single-character typing steps.
- **Three-Mode Paste Guard & Single-Line Multiline Picker**: Confirms single trailing newlines by default, keeps dangerous command patterns non-bypassable, offers three explicit transforms (**Paste as is**, **Paste without trailing line break**, **Collapse into one line**) with exact previews, and opens a line-choice modal (with masked `Zeroizing` handling for secrets) instead of silently gluing multiline pastes in single-line inputs.
- **Exact Keyboard Routing & Virtualized List Scrolling**: Handles native `Copy`/`Cut`/`Paste` adapter events and empty-clipboard internal file paste in Commander, SSH Explorer, File Picker, and Image Viewer; separates `Alt+Enter` (permissions) from `Enter`, `Ctrl+PageUp/PageDown` (tabs) from `Ctrl+Shift+PageUp/PageDown` (`OSC 133` prompt jumps), and `Backspace` type-ahead expiry with a visible search badge; fixes off-screen keyboard scrolling in AWS S3 and Compare virtual lists.
- **Automation Target Binding, Output Triggers & MultiSplit Persistence**: Binds Snippets, Host Tools, and Port Forwards explicitly to a visible target tab with safe lockouts on close; preserves `enabled` flags, enforces the 128-rule trigger cap with overflow retention, and protects corrupt trigger and `workspaces.json` files with backup/recovery; resolves `Run on N Hosts` variables per target with diff previews, freezes snippet UUID/timestamp snapshots across repaints, and persists 2/3/4-pane `MultiSplit` layouts.
- **External Edit Safety, S3 Transfers, SMB/NFS & VNC Stability**: Distinguishes missing, modified, unchanged, and failed-check remote files during external edits with `SSH_FXF_EXCL` exclusive recreate, persistent unsynced retry queues, and atomic staged server reload; guards S3 folder creation with `If-None-Match: *`, splits batch overwrite **Skip file** vs **Cancel remaining**, validates full `Content-Range` and `ETag` on download resume, isolates profile test results in S3 and SMB/NFS, and prevents VNC type-text requests from hijacking later local pastes.
- Synchronized with Windows `6.37.6.5` from the same source tree.

## 6.37.5.4

Major platform-wide release introducing pipelined SFTP transfers and direct SFTP-to-SFTP relay, zero-plugin terminal completion, live `-L`/`-R`/`-D` port forwarding, BandedAscii cold scrollback compaction, 2x2 split panes with Vi Copy Mode, parameterized snippets, native Markdown/JSON/Diff/Large-Log readers, local `ctl` CLI control, built-in TOTP and `.ppk` private key decoding, inline terminal graphics, and deep SSH/RDP/VNC security, reliability, and UI refinements across all six languages.

### Security
- **Cross-Key-Type Host-Key Guard & Durable Storage**: Rejects any host-key mismatch across key algorithms (`ed25519`/`ecdsa`/`rsa`) with `ssh-keygen -lf` verification hints, strengthens `storage::write_atomic` with `MOVEFILE_WRITE_THROUGH` and directory flush, protects `ProxyCommand` against CVE-2023-51385 tokens and orphan processes, and adds a POSIX shell-word lexer for AI command validation and network identifier masking.
- **Safe Remote File Open Policy & Release Signature Verification**: Blocks executable and trailing-dot masquerade extensions and inspects Windows file associations via `AssocQueryStringW` before launching external editors, enforces `Paste Guard` across clipboard, completion, and Markdown code insertion, validates `OSC 7` host authority, adds `CsiLimiter` and write-only `OSC 52`, and verifies Ed25519 `sshsig` release manifests.
- **Built-in RFC 6238 TOTP, In-Memory `.ppk` Decoding, Streamer Mode & Policy Enforcement**: Persists TOTP secrets in the encrypted Vault and clears temporary `.ppk` import state on close, extends Streamer Mode masking across SSH status bars, detached window titles, bookmarks, link previews, port forwards, and notifications, enforces WinRM and `ctl` `allow_ssh` enterprise policies, guards `PROD` VNC sessions on exit and macro runs, and builds redacted diagnostic ZIP archives asynchronously.

### Performance & SFTP
- **Pipelined SFTP, `tar` Streaming & Zero-Disk SFTP Relay**: Adds adaptive windowed SFTP pipelining with short-read tail completion, `readdir` OOM limits, 64 KiB tail SHA-256 resume verification and configurable transfer checksums, 15s stall watchdogs, atomic non-`sudo` remote saves, pure-Rust POSIX `ustar`/PAX `tar`-over-SSH streaming, direct RAM-buffered SFTP-to-SFTP relay, and Windows/Linux `KeepAwake` guards.
- **Cold Scrollback Compaction & `0 FPS` Idle Efficiency**: Compacts aged scrollback into `BandedAscii` and `Cold` tiers (preserving `Cell == 32` bytes and bit-identical CJK/combining/OSC 8/OSC 133), pauses cursor repaints after 8 seconds of inactivity, eliminates idle wakeups for cold RDP sessions and minimalist progress indicators, frees evicted inline-image GPU textures, and moves terminal export, highlight JSON I/O, `.cast` recording I/O, and external file launches off the UI thread.

### Terminal & Productivity
- **Zero-Plugin Completion, Clipboard/Drop Intake & Cyrillic `Ctrl`-Chords**: Provides local inline/popup command completion (`Off`/`Inline`/`List`/`Hybrid`) with async history persistence, Explorer/WSL cache updates, and `Paste Guard`-safe acceptance; moves PNG/file clipboard intake off the UI thread with direct SSH upload; and maps non-Latin `Ctrl` shortcuts via physical keys without affecting Dvorak/Colemak layouts.
- **Live `-L`/`-R`/`-D` Port Forwarding, Auto-Reconnect & Host Tools**: Runs non-blocking local, remote, and SOCKS4/5+HTTP CONNECT forwards inside active SSH sessions with profile saving and one-click remote port detection, wires `GraceSnapshot` auto-reconnect with OS network-change backoff reset and `PROD`-safe post-reconnect hooks, and delivers live on-demand Host Tools (ports, services, containers, logs, and policy-gated actions), monitoring leases, per-endpoint SSH reachability, smart tab activity/AI-CLI badges, and a full Output Triggers editor.
- **2x2 Splits, Vi Copy Mode, Snippets, Readers & Inline Graphics**: Renders 2/3/4-pane resizable `MultiSplit` layouts with `Zoom Pane` and `BroadcastGroups` controls; adds keyboard Vi Copy Mode (`Ctrl+Shift+X`) with visual selection, status banners, and ended-tab support; wires interactive `OSC 133` command folding, a VT100 `asciicast v2` player, parameterized snippets synced across Command Palette and Run on N Hosts, Markdown incident report generation, Summon Hotkey configuration, safe inline graphics, and unified event-driven `ctl` CLI control.
- **Terminal Gutter Layout & Complete Live UI Integration**: Reserves `6 px` of left terminal padding so `4 px` command-status gutter markers render cleanly with a `2 px` gap and never overlap line text; restores `Shift+RightClick` context menus under right-click paste mode, fixes detached terminal/RDP fullscreen and keyboard shortcuts (`Ctrl+K`, `Ctrl+Shift+T`), aligns line-height hit-testing and smooth cursor rendering, and completes 6-language localization and `75–175%` DPI layout polish across all dialogs and panels.

### SMB, Network Shares & AWS S3
- **SMB Lease Lifecycle, Preflight & Profile Ergonomics**: Adds safe lease replacement and an explicit **Disconnect** action on active shares (resolving Windows error `1219` credential conflicts while preserving newly mounted shares), cancellable TCP `:445` preflight with non-blocking **Abort**, UNC/URI auto-parsing, legacy Vault key fallback, Domain positioned above Password with preserved manual input, Vault skips for NFS/guest/empty-user profiles, **Test Connection**, dirty-tracked **Save**, snapshot recovery, and localized SMB, NFS, and proxy diagnostics.
- **Cross-Platform SMB File Operations & Commander Integration**: Hardens Windows UNC Access-Based Enumeration ancestor checks and `ReparseTag` surrogate validation so deduplicated SMB files open and copy cleanly; adds FUSE/CIFS-safe copy, save, and extract semantics (non-fatal metadata preservation, closed file descriptors before rename, `renameat2`/`hard_link` fallback, and synthetic inode tolerance), Linux `gio mount` and `mount.cifs` parity, named SMB endpoints in Commander with mount-root `Up` clamping, and coalesced cached-metadata directory listings.
- **AWS S3 Connection, Vault & Proxy Reliability**: Reorders Bucket and Endpoint URL fields above access keys with manual-input preservation, introduces a clean connecting phase that keeps form inputs intact on error, clears stale STS session tokens in Vault on save, unifies Vault autofill into a single action, adds clean disconnect and transfer-abort confirmation on window close, decouples proxy binding with bypass-rule support and surfaced proxy diagnostics, isolates custom S3 endpoint Vault keys with normalized region handling, and reports full SDK HTTP status and `x-amz-bucket-region` hints with automatic region retry.
- **AWS S3 Transfers & Virtualized Object Browser**: Adds modal overwrite confirmation on existing keys, checksum fallback for custom S3 endpoints, validated `Range`/`Content-Range` download resume, streaming upload progress with `0 FPS` idle efficiency, and a virtualized object list featuring keyboard navigation, human-readable sizes, quick filtering, multi-file upload, folder prefix creation, modal-confirmed deletion, and a right-click context menu.

### Desktop UX, Shortcuts & Navigation
- **Unified Clipboard, Text Inputs & Copyable Data**: Adds unified right-click context menus (`Undo`, `Cut`, `Copy`, `Paste`, `Select All`) and newline paste sanitization across text inputs, disables `Cut`/`Copy` and suppresses `Ctrl+X` in masked password fields, and makes untruncated table cells, host-key fingerprints, OAuth codes, AI assistant responses, and SSH footer info directly copyable.
- **Terminal Clipboard, Selection, Search & Quick Menus**: Unifies `Ctrl+Shift+C`, `Ctrl+Shift+V`, `Ctrl+Insert`, and `Shift+Insert` clipboard support, clears selection on `Ctrl+C`, adds double-click word and triple-click line selection (with configurable double-click mode), extends font zoom across all terminal protocols, adds toggleable `Ctrl+Shift+F` search (`Enter`/`Shift+Enter`/`F3` and query-preserving `Esc`), makes SSH `Shift`/`Alt` quick menus configurable (`Ctrl+Alt+P` / `Alt+Shift+H`), and standardizes the terminal right-click menu.
- **Tabs, Navigation Menus & Global Keyboard Control**: Adds tab shortcuts (`Ctrl+Shift+W`, `Ctrl+F4`, `Ctrl+Tab`/`Ctrl+Shift+Tab`, `Ctrl+PgUp`/`Ctrl+PgDn`, and `Ctrl+T`/`Ctrl+W` outside terminal capture), middle-click close, drag-and-drop tab reordering, mouse-wheel scrolling, and **Close Ended Tabs**; displays shortcut labels across navigation menus, enables global `Ctrl+Shift+P` / `F1` Command Palette access from child windows, and provides full keyboard navigation (`Up`/`Down`/`Home`/`End`/`PgUp`/`PgDn`, type-ahead) plus `Enter`/`F2`/`Ctrl+D`/`Del`/`Ctrl+C`/`Ctrl+F`/`Ctrl+Shift+L` shortcuts across Saved Connections, Commander, SSH Explorer, Vault, AWS S3, and Tab Picker.
- **Commander, Text Editor & Image Viewer**: Enables cross-pane `Ctrl+C`/`Ctrl+X` to `Ctrl+V` transfers, a Move progress bar, `Alt+Left`/`Alt+Right`/`Alt+Up` and mouse Back/Forward history, and opening images in the built-in Image Viewer; updates Text Editor with non-destructive drag selection, global `Ctrl+S`/`Ctrl+Shift+S`/`Ctrl+N`/`Ctrl+O`/`Ctrl+W`, `Ctrl+/` comment toggle, cursor-preserving Undo/Redo, read-only Find/Go-To, `Esc`-safe document windows, and a live status bar (`Ln/Col`, encoding, line endings, syntax, zoom); adds Image Viewer fullscreen navigation (`Left`/`Right`), zoom/pan, `Ctrl+C` copy, and `Esc` back to browse.
- **Remote Desktop, Tools & Native Desktop Polish**: Adds RDP `Ctrl+Alt+Break`/`Ctrl+Alt+Home` shortcuts and an `Esc` cursor-release toast; adds VNC RFB clipboard sync toggle, type-text fallback, and fullscreen mode; upgrades the AI composer to multiline (`Shift+Enter` newline, smart `Up`/`Down` history); adds browser `Ctrl+L`, calculator `=`, macro hotkey labels with step Undo/Move, Ping delete and Scheduler unsaved-change confirmations, Key Generator short-passphrase warnings, sortable Sockets and Topology tables, Welcome 3D card context menus, `WinRM` under `+`, tray default action with **New Local Terminal**, root `F11` fullscreen, Win32 caption system menu and native maximize-button window tiling (`HTMAXBUTTON`), logical left-to-right dialog `Tab` order, `Enter` confirmation on modals, and 6-language localization fixes.
- Synchronized with Fedora `6.37.5-1.fc45` from the same source tree.

## 6.37.5-1.fc45

Major platform-wide release introducing pipelined SFTP transfers and direct SFTP-to-SFTP relay, Fedora Secret Service auto-unlock, Linux RDP file clipboard parity, zero-plugin terminal completion, live `-L`/`-R`/`-D` port forwarding, BandedAscii cold scrollback compaction, 2x2 split panes with Vi Copy Mode, parameterized snippets, native Markdown/JSON/Diff/Large-Log readers, local `ctl` CLI control, built-in TOTP and `.ppk` private key decoding, inline terminal graphics, and deep SSH/RDP/VNC security, reliability, and UI refinements across all six languages.

### Security
- **Cross-Key-Type Host-Key Guard & Fedora Keyring Auto-Unlock**: Rejects any host-key mismatch across key algorithms (`ed25519`/`ecdsa`/`rsa`) with `ssh-keygen -lf` verification hints, automatically unlocks locked Freedesktop Secret Service collections before reporting missing Vault keys, flushes directories on atomic writes, protects `ProxyCommand` against CVE-2023-51385 tokens and orphan process groups, and adds a POSIX shell-word lexer for AI command validation and network identifier masking.
- **Safe Remote File Open Policy & Release Signature Verification**: Blocks executable/desktop-entry masquerades before launching external editors, enforces `Paste Guard` across clipboard, completion, and Markdown code insertion, validates `OSC 7` host authority, adds `CsiLimiter` and write-only `OSC 52`, hardens Linux updater paths (`/usr/bin/rpm`, `/usr/bin/dnf5`, `/usr/bin/pkexec`), and verifies Ed25519 `sshsig` release manifests.
- **Built-in RFC 6238 TOTP, In-Memory `.ppk` Decoding, Streamer Mode & Policy Enforcement**: Persists TOTP secrets in the encrypted Vault and clears temporary `.ppk` import state on close, auto-discovers standard Linux and containerized SSH agent sockets, extends Streamer Mode masking across status bars, detached window titles, bookmarks, link previews, port forwards, and notifications, enforces WinRM and `ctl` `allow_ssh` policies, guards `PROD` VNC sessions, and builds redacted diagnostic ZIP archives asynchronously.

### Performance & SFTP
- **Pipelined SFTP, `tar` Streaming & Zero-Disk SFTP Relay**: Adds adaptive windowed SFTP pipelining with short-read tail completion, `readdir` OOM limits, 64 KiB tail SHA-256 resume verification and configurable transfer checksums, 15s stall watchdogs, atomic non-`sudo` remote saves, pure-Rust POSIX `ustar`/PAX `tar`-over-SSH streaming, direct RAM-buffered SFTP-to-SFTP relay, and `systemd-inhibit` sleep guards.
- **Cold Scrollback Compaction, Linux RDP File Clipboard & `0 FPS` Idle Efficiency**: Compacts aged scrollback into `BandedAscii` and `Cold` tiers (preserving `Cell == 32` bytes), adds `text/uri-list` / `x-special/gnome-copied-files` file clipboard support and `xrdp 0.10` drive-path normalization for Linux RDP, pauses cursor repaints after 8 seconds of inactivity, eliminates idle wakeups for cold RDP sessions, frees evicted inline-image GPU textures, and moves exports and `.cast` I/O off the UI thread.

### Terminal & Productivity
- **Zero-Plugin Completion, Clipboard/Drop Intake & Cyrillic `Ctrl`-Chords**: Provides local inline/popup command completion (`Off`/`Inline`/`List`/`Hybrid`) with async history persistence, Explorer/WSL cache updates, and `Paste Guard`-safe acceptance; moves PNG/URI clipboard intake off the UI thread with direct SSH upload; and maps non-Latin `Ctrl` shortcuts via physical keys without affecting Dvorak/Colemak layouts.
- **Live `-L`/`-R`/`-D` Port Forwarding, Auto-Reconnect & Host Tools**: Runs non-blocking local, remote, and SOCKS4/5+HTTP CONNECT forwards inside active SSH sessions with profile saving and one-click remote port detection, wires `GraceSnapshot` auto-reconnect with Linux `AF_NETLINK` network-change backoff reset and `PROD`-safe post-reconnect hooks, and delivers live on-demand Host Tools (ports, services, containers, logs, and policy-gated actions), monitoring leases, per-endpoint SSH reachability, smart tab activity/AI-CLI badges, and a full Output Triggers editor.
- **2x2 Splits, Vi Copy Mode, Snippets, Readers & Inline Graphics**: Renders 2/3/4-pane resizable `MultiSplit` layouts with `Zoom Pane` and `BroadcastGroups` controls; adds keyboard Vi Copy Mode (`Ctrl+Shift+X`) with visual selection, status banners, and ended-tab support; wires interactive `OSC 133` command folding, a VT100 `asciicast v2` player, parameterized snippets synced across Command Palette and Run on N Hosts, Markdown incident report generation, Summon Hotkey configuration (with clear Wayland platform notices), safe inline graphics, and unified event-driven `ctl` CLI control.
- **Terminal Gutter Layout & Complete Live UI Integration**: Reserves `6 px` of left terminal padding so `4 px` command-status gutter markers render cleanly with a `2 px` gap and never overlap line text; restores `Shift+RightClick` context menus under right-click paste mode, fixes detached terminal/RDP fullscreen and keyboard shortcuts (`Ctrl+K`, `Ctrl+Shift+T`), aligns line-height hit-testing and smooth cursor rendering, and completes 6-language localization and `75–175%` DPI layout polish across all dialogs and panels.

### SMB, Network Shares & AWS S3
- **Linux SMB Mounting (`gio mount` & `mount.cifs`), Lease Lifecycle & Preflight**: Parses `gio mount` interactive prompts reliably with subdirectory splitting, guest/anonymous access, and single-attempt password caps; strengthens `mount.cifs` with IPv6 `-o ip=`, zero-wiped `tmpfs` credential files, and non-interactive shutdown unmounting; adds safe lease replacement and an explicit **Disconnect** action on active shares, cancellable TCP `:445` preflight with non-blocking **Abort**, UNC/URI auto-parsing, legacy Vault key fallback, Domain positioned above Password with preserved manual input, Vault skips for NFS/guest/empty-user profiles, **Test Connection**, dirty-tracked **Save**, snapshot recovery, and localized SMB, NFS, and proxy diagnostics.
- **FUSE/CIFS File Operations & Commander Integration**: Adds FUSE/CIFS-safe file copy, save, and extract semantics (non-fatal metadata preservation, closed file descriptors before rename, `renameat2`/`hard_link` fallback, and synthetic inode tolerance), named SMB endpoints in Commander with Linux mount-root `Up` clamping, coalesced cached-metadata directory listings, and cross-platform Windows UNC Access-Based Enumeration and deduplicated-file parity.
- **AWS S3 Connection, Vault & Proxy Reliability**: Reorders Bucket and Endpoint URL fields above access keys with manual-input preservation, introduces a clean connecting phase that keeps form inputs intact on error, clears stale STS session tokens in Vault on save, unifies Vault autofill into a single action, adds clean disconnect and transfer-abort confirmation on window close, decouples proxy binding with bypass-rule support and surfaced proxy diagnostics, isolates custom S3 endpoint Vault keys with normalized region handling, and reports full SDK HTTP status and `x-amz-bucket-region` hints with automatic region retry.
- **AWS S3 Transfers & Virtualized Object Browser**: Adds modal overwrite confirmation on existing keys, checksum fallback for custom S3 endpoints, validated `Range`/`Content-Range` download resume, streaming upload progress with `0 FPS` idle efficiency, and a virtualized object list featuring keyboard navigation, human-readable sizes, quick filtering, multi-file upload, folder prefix creation, modal-confirmed deletion, and a right-click context menu.

### Desktop UX, Shortcuts & Navigation
- **Unified Clipboard, Text Inputs & Copyable Data**: Adds unified right-click context menus (`Undo`, `Cut`, `Copy`, `Paste`, `Select All`) and newline paste sanitization across text inputs, disables `Cut`/`Copy` and suppresses `Ctrl+X` in masked password fields, and makes untruncated table cells, host-key fingerprints, OAuth codes, AI assistant responses, and SSH footer info directly copyable.
- **Terminal Clipboard, Selection, Search & Quick Menus**: Unifies `Ctrl+Shift+C`, `Ctrl+Shift+V`, `Ctrl+Insert`, and `Shift+Insert` clipboard support, clears selection on `Ctrl+C`, adds double-click word and triple-click line selection (with configurable double-click mode), extends font zoom across all terminal protocols, adds toggleable `Ctrl+Shift+F` search (`Enter`/`Shift+Enter`/`F3` and query-preserving `Esc`), makes SSH `Shift`/`Alt` quick menus configurable (`Ctrl+Alt+P` / `Alt+Shift+H`), and standardizes the terminal right-click menu.
- **Tabs, Navigation Menus & Global Keyboard Control**: Adds tab shortcuts (`Ctrl+Shift+W`, `Ctrl+F4`, `Ctrl+Tab`/`Ctrl+Shift+Tab`, `Ctrl+PgUp`/`Ctrl+PgDn`, and `Ctrl+T`/`Ctrl+W` outside terminal capture), middle-click close, drag-and-drop tab reordering, mouse-wheel scrolling, and **Close Ended Tabs**; displays shortcut labels across navigation menus, enables global `Ctrl+Shift+P` / `F1` Command Palette access from child windows, and provides full keyboard navigation (`Up`/`Down`/`Home`/`End`/`PgUp`/`PgDn`, type-ahead) plus `Enter`/`F2`/`Ctrl+D`/`Del`/`Ctrl+C`/`Ctrl+F`/`Ctrl+Shift+L` shortcuts across Saved Connections, Commander, SSH Explorer, Vault, AWS S3, and Tab Picker.
- **Commander, Text Editor & Image Viewer**: Enables cross-pane `Ctrl+C`/`Ctrl+X` to `Ctrl+V` transfers, a Move progress bar, `Alt+Left`/`Alt+Right`/`Alt+Up` and mouse Back/Forward history, and opening images in the built-in Image Viewer; updates Text Editor with non-destructive drag selection, global `Ctrl+S`/`Ctrl+Shift+S`/`Ctrl+N`/`Ctrl+O`/`Ctrl+W`, `Ctrl+/` comment toggle, cursor-preserving Undo/Redo, read-only Find/Go-To, `Esc`-safe document windows, and a live status bar (`Ln/Col`, encoding, line endings, syntax, zoom); adds Image Viewer fullscreen navigation (`Left`/`Right`), zoom/pan, `Ctrl+C` copy, and `Esc` back to browse.
- **Remote Desktop, Tools & Desktop Polish**: Adds RDP `Ctrl+Alt+Break`/`Ctrl+Alt+Home` shortcuts and an `Esc` cursor-release toast; adds VNC RFB clipboard sync toggle, type-text fallback, and fullscreen mode; upgrades the AI composer to multiline (`Shift+Enter` newline, smart `Up`/`Down` history); adds browser `Ctrl+L`, calculator `=`, macro hotkey labels with step Undo/Move, Ping delete and Scheduler unsaved-change confirmations, Key Generator short-passphrase warnings, sortable Sockets and Topology tables, Welcome 3D card context menus, `WinRM` under `+`, tray default action with **New Local Terminal**, root `F11` fullscreen, logical left-to-right dialog `Tab` order, `Enter` confirmation on modals, and 6-language localization fixes.
- Synchronized with Windows `6.37.5.4` from the same source tree.
## 6.37.4.2

Comprehensive stability, security, and platform-hardening release refining detached windows, software rendering, OpenSSH SFTP safety, host-key and Vault credential guarantees, fleet SSH workflows, `ZMODEM` serial reliability, enterprise policy enforcement, and `75–175%` DPI layout across all six UI languages.

### Performance
- **Direct3D 12 WARP Software Renderer**: Routes `Software` graphics mode on Windows through the Direct3D 12 WARP adapter via `WgpuSetup::Existing` with automatic Glow/OpenGL fallback so CPU-rendered sessions stay reliable on headless, virtualized, and remote hosts without touching a discrete GPU.

### Security
- **Host-Key Enforcement & Legacy Algorithm Stripping**: Enforces `@revoked` `known_hosts` rejections before accepting any connection and strictly strips legacy SHA-1 and DSS algorithms unless legacy compatibility is explicitly enabled on the profile.
- **OpenSSH SFTP Askpass, `sudo` Editor & Verified Moves**: Hardens Windows `SSH_ASKPASS` handling for OpenSSH SFTP, writes elevated `sudo` remote edits atomically, and preserves source files whenever a cross-host or SFTP move cannot be verified end-to-end.
- **Atomic Vault Named Credentials & Pattern Matching**: Commits Named Credential metadata atomically in the encrypted Vault and improves host-pattern matching for bracketed IPv6 addresses and explicit `:port` targets.
- **Enterprise Policy Hardening**: Enforces read-only organization policy restrictions consistently across local servers, reachability probes, topology maps, scheduled tasks, macros, and saved connection cards.

### Bug Fixes
- **Detached Terminal, RDP & SSH Explorer**: Restores full keyboard capture (`Ctrl+C`, `Ctrl+X`, `Ctrl+V`, `AltGr`, and font zoom) in detached terminal windows, fixes live frame rendering and fullscreen toggling in detached RDP windows, and isolates detached `SSH Explorer` context menus and remote file editor targets from the main workspace.
- **`Run on N Hosts` & `ssh-copy-id` Reliability**: Preserves `ProxyJump`, SSH agent authentication, encrypted-key passphrases, and ad-hoc target handling across fleet runs and public-key deployment.
- **`ZMODEM` Raw Mode & ConPTY Safety**: Switches Serial and Telnet links into clean raw mode during `ZMODEM` transfers and prevents unintended ConPTY stream interference on Windows.

### Interface
- **Appearance, Environment Labels & Cold Tab Reopen**: Makes all Appearance settings and custom Environment Labels directly reachable from settings and profile editors, and restores `Ctrl+Shift+T` closed-tab reopening cleanly in Cold Tab mode.
- **6-Language `75–175%` DPI Layout Polish**: Tightens label alignment, wrapping, and dialog spacing across English, Russian, German, Spanish, French, and Simplified Chinese from `75%` to `175%` UI scale.
- Synchronized with Fedora `6.37.4-1.fc45` from the same source tree.

## 6.37.4-1.fc45

Comprehensive stability, security, and platform-hardening release refining detached windows, software rendering fallback, OpenSSH SFTP safety, host-key and Vault credential guarantees, fleet SSH workflows, `ZMODEM` serial reliability, enterprise policy enforcement, and `75–175%` DPI layout across all six UI languages.

### Performance
- **Software Graphics Mode & Fallback**: Hardens `Software` graphics mode initialization with clean OpenGL/Glow fallback so CPU-rendered sessions stay reliable on virtualized and Wayland/X11 desktop environments.

### Security
- **Host-Key Enforcement & Legacy Algorithm Stripping**: Enforces `@revoked` `known_hosts` rejections before accepting any connection and strictly strips legacy SHA-1 and DSS algorithms unless legacy compatibility is explicitly enabled on the profile.
- **OpenSSH SFTP, `sudo` Editor & Verified Moves**: Hardens OpenSSH SFTP credential handling, writes elevated `sudo` remote edits atomically, and preserves source files whenever a cross-host or SFTP move cannot be verified end-to-end.
- **Atomic Vault Named Credentials & Pattern Matching**: Commits Named Credential metadata atomically in the encrypted Vault and improves host-pattern matching for bracketed IPv6 addresses and explicit `:port` targets.
- **Enterprise Policy Hardening**: Enforces read-only organization policy restrictions consistently across local servers, reachability probes, topology maps, scheduled tasks, macros, and saved connection cards.

### Bug Fixes
- **Detached Terminal, RDP & SSH Explorer**: Restores full keyboard capture (`Ctrl+C`, `Ctrl+X`, `Ctrl+V`, `AltGr`, and font zoom) in detached terminal windows, fixes live frame rendering and fullscreen toggling in detached RDP windows, and isolates detached `SSH Explorer` context menus and remote file editor targets from the main workspace.
- **`Run on N Hosts` & `ssh-copy-id` Reliability**: Preserves `ProxyJump`, SSH agent authentication, encrypted-key passphrases, and ad-hoc target handling across fleet runs and public-key deployment.
- **`ZMODEM` Raw Mode on Serial & Telnet**: Switches Serial and Telnet links into clean raw mode during `ZMODEM` transfers so binary frames never corrupt terminal state.

### Interface
- **Appearance, Environment Labels & Cold Tab Reopen**: Makes all Appearance settings and custom Environment Labels directly reachable from settings and profile editors, and restores `Ctrl+Shift+T` closed-tab reopening cleanly in Cold Tab mode.
- **6-Language `75–175%` DPI Layout Polish**: Tightens label alignment, wrapping, and dialog spacing across English, Russian, German, Spanish, French, and Simplified Chinese from `75%` to `175%` UI scale.
- Synchronized with Windows `6.37.4.2` from the same source tree.

## 6.37.3.1

Comprehensive reliability, security, and workflow refinement release hardening detached terminal and RDP windows, end-to-end `ZMODEM` transfers, interactive SFTP conflict handling, named Vault credential policies, staged `Run on N Hosts`, `ssh-copy-id`, Cold Tabs, and Named Workspace Sets.

### Security
- **Named Vault Credentials & Host Key Protection**: Preloads named credentials on startup, evaluates host-pattern and plaintext-protocol policies before unlock prompts, tracks `AuthFailed` rejections across SSH, SFTP, RDP, FTP, `Run on N Hosts`, and `ssh-copy-id`, and checks `@revoked` `known_hosts` entries first while defaulting changed host-key dialogs to **Reject** with a 6-character SHA-256 confirmation suffix.
- **Production Barriers & Policy Launch Guards**: Extends environment badges and red `PROD` top stripes across RDP, VNC, FTP/SFTP, and Serial/Telnet profiles, guards detached `PROD` terminal/RDP close and destructive file actions without accidental `Enter` repeats, routes history-popup pastes through Paste Guard, and enforces organization policies across saved launches, Welcome cards, and Command Palette quick connect.

### Terminal
- **End-to-End `ZMODEM` & Single-Pass Logging**: Filters `ZMODEM` streams end-to-end across SSH, Serial, and Telnet without leaking transfer frames into scrollback or logs, restores trailing shell bytes cleanly on completion or `Ctrl+X` cancellation, eliminates duplicate `Plain`-mode logging while safely creating log directories, and locks keyboard, mouse, paste, and `BREAK` input when log write-lock is triggered.
- **Shell Integration, Highlighting & Overlapped COM**: Preserves `OSC 133` prompt markers after scrollback clears, fixes `Bash` hook exit-code capture and `Ctrl+Shift+PageUp` / `Ctrl+Shift+PageDown` prompt navigation in ended tabs, merges custom keyword highlights cleanly with viewport highlighting, removes duplicate `OSC 8` link previews, and buffers Windows COM keystrokes across `BREAK` with cancellable overlapped writes.

### SSH & Files
- **Interactive SFTP Conflicts & OpenSSH Fixes**: Wires non-blocking conflict prompts (`Overwrite`, `Skip`, `Keep renamed`, `If newer`, disabling `Apply to all` for `PROD` overwrites) across OpenSSH SFTP, `libssh2` SFTP, and local transfers with optional SHA-256 verification, enables OpenSSH SFTP automatically in SSH Explorer when needed, and forwards **Open terminal here** cleanly from file panes.
- **`Run on N Hosts` & `ssh-copy-id` Upgrades**: Resolves named and profile Vault secrets automatically for fleet runs, keeps `PROD Canary` ready before batch execution, moves JSON/TSV/XLSX result exports off the UI thread, and adds **Deploy public key (`ssh-copy-id`)** actions to saved SSH cards and active SSH menus.

### Interface
- **Detached Windows, Cold Tabs & Workspace Sets**: Fixes keyboard input, deferred paste, and `PROD` close protection in detached terminal and RDP windows, lets Command Palette focus detached sessions, completes Cold Tab wave launching with `R` quick-launch and persistent cold state, and adds a **Workspace Sets** dialog for saving and restoring named tab groups.
- **Importers, Diagnostics & Stability Fixes**: Improves OpenSSH `Match host` evaluation, avoids insecure fallback for imported XML `telnet/ssl` entries, adds `rdp://`, `vnc://`, and `sftp://` quick-connect routing in Command Palette, fixes Winsock `10061` / Linux `111` RDP error classification, eliminates idle repaint churn in minimalist mode, and fixes pinned-tab background persistence.
- Synchronized with Fedora `6.37.3-1.fc45` from the same source tree.

## 6.37.3-1.fc45

Comprehensive reliability, security, and workflow refinement release hardening detached terminal and RDP windows, end-to-end `ZMODEM` transfers, interactive SFTP conflict handling, named Vault credential policies, staged `Run on N Hosts`, `ssh-copy-id`, Cold Tabs, and Named Workspace Sets.

### Security
- **Named Vault Credentials & Host Key Protection**: Preloads named credentials on startup, evaluates host-pattern and plaintext-protocol policies before unlock prompts, tracks `AuthFailed` rejections across SSH, SFTP, RDP, FTP, `Run on N Hosts`, and `ssh-copy-id`, and checks `@revoked` `known_hosts` entries first while defaulting changed host-key dialogs to **Reject** with a 6-character SHA-256 confirmation suffix.
- **Production Barriers & Policy Launch Guards**: Extends environment badges and red `PROD` top stripes across RDP, VNC, FTP/SFTP, and Serial/Telnet profiles, guards detached `PROD` terminal/RDP close and destructive file actions without accidental `Enter` repeats, routes history-popup pastes through Paste Guard, and enforces organization policies across saved launches, Welcome cards, and Command Palette quick connect.

### Terminal
- **End-to-End `ZMODEM` & Single-Pass Logging**: Filters `ZMODEM` streams end-to-end across SSH, Serial, and Telnet without leaking transfer frames into scrollback or logs, restores trailing shell bytes cleanly on completion or `Ctrl+X` cancellation, eliminates duplicate `Plain`-mode logging while safely creating log directories, and locks keyboard, mouse, paste, and `BREAK` input when log write-lock is triggered.
- **Shell Integration & Highlighting Refinements**: Preserves `OSC 133` prompt markers after scrollback clears, fixes `Bash` hook exit-code capture and `Ctrl+Shift+PageUp` / `Ctrl+Shift+PageDown` prompt navigation in ended tabs, merges custom keyword highlights cleanly with viewport highlighting, and removes duplicate `OSC 8` link previews.

### SSH & Files
- **Interactive SFTP Conflicts & OpenSSH Fixes**: Wires non-blocking conflict prompts (`Overwrite`, `Skip`, `Keep renamed`, `If newer`, disabling `Apply to all` for `PROD` overwrites) across OpenSSH SFTP, `libssh2` SFTP, and local transfers with optional SHA-256 verification, enables OpenSSH SFTP automatically in SSH Explorer when needed, and forwards **Open terminal here** cleanly from file panes.
- **`Run on N Hosts` & `ssh-copy-id` Upgrades**: Resolves named and profile Vault secrets automatically for fleet runs, keeps `PROD Canary` ready before batch execution, moves JSON/TSV/XLSX result exports off the UI thread, and adds **Deploy public key (`ssh-copy-id`)** actions to saved SSH cards and active SSH menus.

### Interface
- **Detached Windows, Cold Tabs & Workspace Sets**: Fixes keyboard input, deferred paste, and `PROD` close protection in detached terminal and RDP windows, lets Command Palette focus detached sessions, completes Cold Tab wave launching with `R` quick-launch and persistent cold state, and adds a **Workspace Sets** dialog for saving and restoring named tab groups.
- **Importers, Diagnostics & Stability Fixes**: Improves OpenSSH `Match host` evaluation, avoids insecure fallback for imported XML `telnet/ssl` entries, adds `rdp://`, `vnc://`, and `sftp://` quick-connect routing in Command Palette, fixes Linux `111` / Winsock `10061` RDP error classification, eliminates idle repaint churn in minimalist mode, and fixes pinned-tab background persistence.
- Synchronized with Windows `6.37.3.1` from the same source tree.

## 6.37.2.1

Major terminal safety, productivity, and fleet-operations release adding smart Paste Guard, `PROD`/`STG`/`LAB` environment barriers, unified Command Palette (`Ctrl+K`) with Quick Connect, `OSC 8` hyperlinks and `OSC 133` shell integration, staged Run on N Hosts with Canary and Diff, built-in `ZMODEM`, `ssh-copy-id`, external session importers, named Vault credentials, a `known_hosts` manager, advanced session logging/HTML export, SFTP conflict resolution, Cold Tabs, and overlapped Windows COM I/O.

### Security
- **Smart Paste Guard & Unified Clipboard Input**: Intercepts multi-line pastes, single trailing line breaks on `PROD` sessions, and hidden C0/C1, zero-width, and Bidi-override characters across `Ctrl+Shift+V`, `Shift+Insert`, mouse paste, context menus, and `Broadcast` with **Paste**, **Paste without line breaks**, and **Cancel** actions; unifies `Ctrl+Shift+C`/`Ctrl+Insert` copying (never sending `SIGINT`) and adds configurable `Copy on select` and mouse paste modes.
- **Environment Labels (`PROD` / `STG` / `LAB`) & Production Barriers**: Adds built-in and custom environment tags (`environments.json`) across SSH, RDP, VNC, FTP/SFTP, and Serial/Telnet profiles with compact card/tab badges, a `2pt` crimson top edge on active `PROD` terminals, verified `user@host:port` status display, default `Broadcast` exclusion for `PROD` tabs, strict Paste Guard, and `[PROD]` confirmation banners on destructive actions.
- **Named Vault Credentials & `known_hosts` Manager**: Adds reusable named credentials in the encrypted Vault with host-pattern scoping, plaintext-protocol protection, and automatic `AuthFailed` rejection tracking (`mark_rejected`) to prevent account lockouts; introduces a native **Known Hosts** manager covering QUASAR and OpenSSH `~/.ssh/known_hosts` (including hashed `|1|` HMAC-SHA1 lookup and atomic `.bak` removal) plus a 6-character SHA-256 fingerprint hard stop before replacing a changed host key.

### Terminal
- **Clickable `OSC 8` Hyperlinks & `Ctrl+Click` URLs**: Adds sparse per-row `OSC 8` hyperlink tracking (keeping `vt100::Cell` at `32` bytes) and `Ctrl+Click` URL previews with strict scheme blocking, mismatched-domain phishing confirmation, `airgapped` policy enforcement, and native in-app opening for `ssh://`, `sftp://`, `rdp://`, `vnc://`, and `telnet://` links.
- **`OSC 133` Shell Integration & Prompt Navigation**: Tracks shell prompt, command, and output markers across Bash, Zsh, and Fish hooks for instant `Ctrl+Shift+PageUp` / `Ctrl+Shift+PageDown` prompt navigation, non-zero exit-code gutter markers, and one-click **Copy last command output** (with optional redacted handoff to the AI assistant).
- **Built-in `ZMODEM` (`sz` / `rz`) Transfers**: Adds a pure-Rust in-band `ZMODEM` engine with automatic stream detection, strict filename sanitization, non-overwriting `.part` staging, inline confirmation and progress cards (with two-step confirmation on `PROD`), and clean `Ctrl+X` cancellation across SSH and Serial/Telnet terminals.
- **Session Auto-Logging & HTML/TXT Export**: Adds per-profile and global auto-logging with path templates, `Plain` and `Raw` output-only modes, ISO-8601 line timestamps, size-based rotation, loud error indicators with optional input locking on write failure, and instant self-contained CSP-protected HTML or plain TXT buffer export.

### New Features
- **Run on N Hosts with Canary & Diff**: Executes non-interactive SSH commands across selected profiles or groups through a staged pipeline (`Non-PROD Canary`, `Non-PROD Batch`, explicit `PROD` confirmation, `PROD Canary`, and `PROD Batch`) with stop-on-error and 3-auth-failure lockout protection, identical-output grouping with line-by-line diff view, redacted execution logs, and JSON/TSV/XLSX export.
- **External Session Importers & Full OpenSSH Config**: Adds read-only import parsers with protocol preview and validation for `.mxtsessions`/`.moba` INI bundles, `.reg` registry and Unix session directories, XML/INI session trees, and full OpenSSH `config` (`Include` globs with cycle protection, `ProxyJump`, and `ProxyCommand`), never reading external password blobs.
- **Built-in `ssh-copy-id` Public Key Deployment**: Deploys verified `ssh-key` public keys directly from the Key Generator or SSH menu over `stdin` without shell variable interpolation, enforcing `0700`/`0600` permissions, duplicate detection, SELinux context restoration, and one-click profile key binding.

### Interface
- **Unified Command Palette (`Ctrl+K` / `Ctrl+Shift+P`) & Quick Connect**: Indexes open tabs, Quick Connect targets (`user@host[:port]`, `ssh ...`, and protocol URIs with password stripping), saved connections, and workspace commands into a cached single-pass search palette with sanitized clipboard paste and terminal-safe `Ctrl+K` focus gating.
- **Tab Management, Reopen Closed Tabs & Cold Tabs**: Adds **Copy host address**, **Copy as `ssh` command**, **Close other tabs**, **Close tabs to the right**, an in-memory **Reopen closed tab** stack, preserved scrollback across reconnect dividers, and **Cold Tabs** with 4-way wave launching for saved tab groups and restored `PROD` sessions.
- **SFTP Conflict Cards, Open Terminal Here & Minimalist/Detach Refinements**: Adds interactive SFTP conflict resolution (`Overwrite`, `Skip`, `Keep renamed`, `If newer`, disabling `Apply to all` for `PROD` overwrites), `posix-rename@openssh.com` and `hardlink@openssh.com` support with optional SHA-256 verification, **Open terminal here** in local and SSH Explorer panels, completely flat minimalist screens with zero Quasar backdrop shapes, and full removal of detached tabs from the main window until returned.

### Updates & Platform
- **Serial Presets & Windows Overlapped COM I/O**: Adds one-click vendor Serial presets (`9600 8N1` network consoles and `115200 8N1` Linux/embedded consoles), arbitrary baud rates (`50..=4,000,000`), and native Windows `FILE_FLAG_OVERLAPPED` COM port I/O so keyboard input and `BREAK` signals never stall behind pending reads while idle ports keep minimal CPU usage.
- Synchronized with Fedora `6.37.2-1.fc45` from the same source tree.

## 6.37.2-1.fc45

Major terminal safety, productivity, and fleet-operations release adding smart Paste Guard, `PROD`/`STG`/`LAB` environment barriers, unified Command Palette (`Ctrl+K`) with Quick Connect, `OSC 8` hyperlinks and `OSC 133` shell integration, staged Run on N Hosts with Canary and Diff, built-in `ZMODEM`, `ssh-copy-id`, external session importers, named Vault credentials, a `known_hosts` manager, advanced session logging/HTML export, SFTP conflict resolution, Cold Tabs, and vendor Serial presets.

### Security
- **Smart Paste Guard & Unified Clipboard Input**: Intercepts multi-line pastes, single trailing line breaks on `PROD` sessions, and hidden C0/C1, zero-width, and Bidi-override characters across `Ctrl+Shift+V`, `Shift+Insert`, mouse paste, context menus, and `Broadcast` with **Paste**, **Paste without line breaks**, and **Cancel** actions; unifies `Ctrl+Shift+C`/`Ctrl+Insert` copying (never sending `SIGINT`) and adds configurable `Copy on select` and mouse paste modes.
- **Environment Labels (`PROD` / `STG` / `LAB`) & Production Barriers**: Adds built-in and custom environment tags (`environments.json`) across SSH, RDP, VNC, FTP/SFTP, and Serial/Telnet profiles with compact card/tab badges, a `2pt` crimson top edge on active `PROD` terminals, verified `user@host:port` status display, default `Broadcast` exclusion for `PROD` tabs, strict Paste Guard, and `[PROD]` confirmation banners on destructive actions.
- **Named Vault Credentials & `known_hosts` Manager**: Adds reusable named credentials in the encrypted Vault with host-pattern scoping, plaintext-protocol protection, and automatic `AuthFailed` rejection tracking (`mark_rejected`) to prevent account lockouts; introduces a native **Known Hosts** manager covering QUASAR and OpenSSH `~/.ssh/known_hosts` (including hashed `|1|` HMAC-SHA1 lookup and atomic `.bak` removal) plus a 6-character SHA-256 fingerprint hard stop before replacing a changed host key.

### Terminal
- **Clickable `OSC 8` Hyperlinks & `Ctrl+Click` URLs**: Adds sparse per-row `OSC 8` hyperlink tracking (keeping `vt100::Cell` at `32` bytes) and `Ctrl+Click` URL previews with strict scheme blocking, mismatched-domain phishing confirmation, `airgapped` policy enforcement, and native in-app opening for `ssh://`, `sftp://`, `rdp://`, `vnc://`, and `telnet://` links.
- **`OSC 133` Shell Integration & Prompt Navigation**: Tracks shell prompt, command, and output markers across Bash, Zsh, and Fish hooks for instant `Ctrl+Shift+PageUp` / `Ctrl+Shift+PageDown` prompt navigation, non-zero exit-code gutter markers, and one-click **Copy last command output** (with optional redacted handoff to the AI assistant).
- **Built-in `ZMODEM` (`sz` / `rz`) Transfers**: Adds a pure-Rust in-band `ZMODEM` engine with automatic stream detection, strict filename sanitization, non-overwriting `.part` staging, inline confirmation and progress cards (with two-step confirmation on `PROD`), and clean `Ctrl+X` cancellation across SSH and Serial/Telnet terminals.
- **Session Auto-Logging & HTML/TXT Export**: Adds per-profile and global auto-logging with path templates, `Plain` and `Raw` output-only modes, ISO-8601 line timestamps, size-based rotation, loud error indicators with optional input locking on write failure, and instant self-contained CSP-protected HTML or plain TXT buffer export.

### New Features
- **Run on N Hosts with Canary & Diff**: Executes non-interactive SSH commands across selected profiles or groups through a staged pipeline (`Non-PROD Canary`, `Non-PROD Batch`, explicit `PROD` confirmation, `PROD Canary`, and `PROD Batch`) with stop-on-error and 3-auth-failure lockout protection, identical-output grouping with line-by-line diff view, redacted execution logs, and JSON/TSV/XLSX export.
- **External Session Importers & Full OpenSSH Config**: Adds read-only import parsers with protocol preview and validation for `.mxtsessions`/`.moba` INI bundles, `.reg` registry and Unix session directories, XML/INI session trees, and full OpenSSH `config` (`Include` globs with cycle protection, `ProxyJump`, and `ProxyCommand`), never reading external password blobs.
- **Built-in `ssh-copy-id` Public Key Deployment**: Deploys verified `ssh-key` public keys directly from the Key Generator or SSH menu over `stdin` without shell variable interpolation, enforcing `0700`/`0600` permissions, duplicate detection, SELinux context restoration, and one-click profile key binding.

### Interface
- **Unified Command Palette (`Ctrl+K` / `Ctrl+Shift+P`) & Quick Connect**: Indexes open tabs, Quick Connect targets (`user@host[:port]`, `ssh ...`, and protocol URIs with password stripping), saved connections, and workspace commands into a cached single-pass search palette with sanitized clipboard paste and terminal-safe `Ctrl+K` focus gating.
- **Tab Management, Reopen Closed Tabs & Cold Tabs**: Adds **Copy host address**, **Copy as `ssh` command**, **Close other tabs**, **Close tabs to the right**, an in-memory **Reopen closed tab** stack, preserved scrollback across reconnect dividers, and **Cold Tabs** with 4-way wave launching for saved tab groups and restored `PROD` sessions.
- **SFTP Conflict Cards, Open Terminal Here & Minimalist/Detach Refinements**: Adds interactive SFTP conflict resolution (`Overwrite`, `Skip`, `Keep renamed`, `If newer`, disabling `Apply to all` for `PROD` overwrites), `posix-rename@openssh.com` and `hardlink@openssh.com` support with optional SHA-256 verification, **Open terminal here** in local and SSH Explorer panels, completely flat minimalist screens with zero Quasar backdrop shapes, and full removal of detached tabs from the main window until returned.

### Updates & Platform
- **Serial Console Presets & Cross-Platform Parity**: Adds one-click vendor Serial presets (`9600 8N1` network consoles and `115200 8N1` Linux/embedded consoles) and arbitrary baud rates (`50..=4,000,000`), keeping terminal safety guards, session importers, `OSC 8`/`OSC 133`, `Run on N Hosts`, `ZMODEM`, named Vault credentials, and SFTP workflows synchronized with Windows.
- Synchronized with Windows `6.37.2.1` from the same source tree.

## 6.37.1.1

Major performance, protocol reliability, and enterprise manageability update adding configurable GPU/software graphics modes, minimalist zero-repaint UI, full SFTP over system OpenSSH, SSH KEX diagnostics, RDP NLA retry, terminal output highlighting, tear-off session windows, and read-only organization policy enforcement.

### Performance
- **Graphics Mode & Idle GPU/RAM Optimization**: Added `LowPower` (default integrated GPU), `Software` (CPU rendering without discrete GPU), and `HighPerformance` graphics modes in Appearance settings, eliminated idle repaints in minimalist mode (`0` idle repaints; `<= 1 Hz` background polling otherwise), and compacted inactive terminal buffers on tab switch.
- **Cached Viewport Output Highlighting**: Compiled all active terminal highlight rules into a single `RegexSet` with per-row `(row_hash, rules_revision)` caching and a `4096`-byte prefix cap so large logs and `100 KiB` minified JSON lines stay responsive.

### Terminal
- **SSH KEX Diagnostics & Full OpenSSH SFTP (`ssh -s sftp`)**: Enabled automatic compatibility retry and OpenSSH fallback on `LIBSSH2_ERROR_KEX_FAILURE (-5)` with a post-error `SSH_MSG_KEXINIT` server algorithm probe, an opt-in confirmed `Allow legacy SSH algorithms` profile switch (disabled by default), and a full binary SFTP v3 backend over `ssh -s sftp` so SSH Explorer and file transfers keep working seamlessly under OpenSSH fallback, certificates, and GSSAPI.
- **Terminal Output Highlighting & Rules Editor**: Added 6 built-in presets (Errors, Warnings, Success, Network IPv4/IPv6/MAC, URLs/Paths, HTTP/ISO timestamps) plus a native Rules Editor with custom regex patterns, JSON export/import, automatic disable on `alternate screen`, and preservation of native ANSI colors.
- **Windows ConPTY & TUI Refinements**: Deduplicated identical `pty.resize(rows, cols)` calls and sanitized embedded bracketed-paste end sequences (`ESC [ 201 ~`) before writing to the terminal.

### Interface
- **Tear-Off Session Windows**: Added **Detach to separate window** in the tab context menu and **Return to main window** in the detached header for SSH, Local, Serial, Telnet, and RDP tabs, automatically collapsing active splits, excluding detached windows from `Broadcast` input, and rendering detached SSH Explorer panels without `park_workspace()` thrashing.
- **Minimalist Interface Mode**: Added a **Minimalist interface** toggle right next to **Animation** in the language setup wizard and Appearance settings, disabling animations, glows, and background quasar motion and switching the update indicator to a calm static text label.
- **RDP Diagnostics & Confirmed NLA Retry**: Classified `IronRDP` connection failures (NLA/CredSSP, untrusted TLS certificate, `DOMAIN\user` / `.\user` auth format, port `3389` timeout, RD Gateway, xrdp negotiation) and added a confirmed **Retry without NLA** action for standard RDP profiles while keeping CredSSP strictly enforced for `Restricted Admin` and `RDCleanPath`.

### Security
- **Organization Policy Mode (Read-Only System Policy)**: Added system-managed policy support via `HKLM\SOFTWARE\Policies\QZARTEC\QUASAR` and ACL-verified `%ProgramData%\QZARTEC\QUASAR\policy.json` (with `ssh-only` and `airgapped` presets, fail-closed handling on invalid policy JSON, ADMX/ADML templates, and PowerShell setup script) enforced across UI, backend modules, CLI/URI handlers, command palette, vault saving, and connection export while keeping SSH tunnels unaffected.
- Synchronized with Fedora `6.37.1-1.fc45` from the same source tree.

## 6.37.1-1.fc45

Major performance, protocol reliability, and enterprise manageability update adding configurable graphics modes, minimalist zero-repaint UI, full SFTP over system OpenSSH, SSH KEX diagnostics, RDP NLA retry, terminal output highlighting, tear-off session windows, and read-only Linux system policy enforcement.

### Performance
- **Graphics Mode & Idle GPU/RAM Optimization**: Added `LowPower`, `Software`, and `HighPerformance` graphics modes in Appearance settings, eliminated idle repaints in minimalist mode (`0` idle repaints; `<= 1 Hz` background polling otherwise), and compacted inactive terminal buffers on tab switch.
- **Cached Viewport Output Highlighting**: Compiled all active terminal highlight rules into a single `RegexSet` with per-row `(row_hash, rules_revision)` caching and a `4096`-byte prefix cap so large logs and `100 KiB` minified JSON lines stay responsive.

### Terminal
- **SSH KEX Diagnostics & Full OpenSSH SFTP (`ssh -s sftp`)**: Enabled automatic compatibility retry and OpenSSH fallback on `LIBSSH2_ERROR_KEX_FAILURE (-5)` with a post-error `SSH_MSG_KEXINIT` server algorithm probe, an opt-in confirmed `Allow legacy SSH algorithms` profile switch (disabled by default), and a full binary SFTP v3 backend over `ssh -s sftp` so SSH Explorer and file transfers keep working seamlessly under OpenSSH fallback, certificates, and GSSAPI.
- **Terminal Output Highlighting & Rules Editor**: Added 6 built-in presets (Errors, Warnings, Success, Network IPv4/IPv6/MAC, URLs/Paths, HTTP/ISO timestamps) plus a native Rules Editor with custom regex patterns, JSON export/import, automatic disable on `alternate screen`, and preservation of native ANSI colors.
- **TUI & Bracketed Paste Hardening**: Deduplicated identical `pty.resize(rows, cols)` calls and sanitized embedded bracketed-paste end sequences (`ESC [ 201 ~`) before writing to the terminal.

### Interface
- **Tear-Off Session Windows**: Added **Detach to separate window** in the tab context menu and **Return to main window** in the detached header for SSH, Local, Serial, Telnet, and RDP tabs, automatically collapsing active splits, excluding detached windows from `Broadcast` input, and rendering detached SSH Explorer panels without `park_workspace()` thrashing.
- **Minimalist Interface Mode**: Added a **Minimalist interface** toggle right next to **Animation** in the language setup wizard and Appearance settings, disabling animations, glows, and background quasar motion and switching the update indicator to a calm static text label.
- **RDP Diagnostics & Confirmed NLA Retry**: Classified `IronRDP` connection failures (NLA/CredSSP, untrusted TLS certificate, `DOMAIN\user` / `.\user` auth format, port `3389` timeout, RD Gateway, xrdp negotiation) and added a confirmed **Retry without NLA** action for standard RDP profiles while keeping CredSSP strictly enforced for `Restricted Admin` and `RDCleanPath`.

### Security
- **Organization Policy Mode (Read-Only System Policy)**: Added root-owned `/etc/quasar-terminal/policy.json` (`uid == 0`, `(mode & 0o022) == 0`) support with `ssh-only` and `airgapped` presets, fail-closed handling on invalid policy JSON, and `install-policy.sh`, enforced across UI, backend modules, CLI/URI handlers, command palette, vault saving, and connection export while keeping SSH tunnels unaffected.
- Synchronized with Windows `6.37.1.1` from the same source tree.

## 6.37.0.1

Major reliability, security, and ergonomics release introducing a borderless pulsing update indicator, full end-to-end update protocol logging, automated password vault backups and encrypted connection transfer, live SSH CPU telemetry, and rebuilt desktop file and image dialogs.

### Updates & Platform
- **Borderless Pulsing Update Swarm & Restart Confirmation**: Replaced the framed update banner with a dense, organically pulsating cloud of faintly orange mutating symbols and bright foreground lettering (`0` boxes or borders), paired with a swirling progress vortex and a mandatory pre-restart confirmation dialog before closing QUASAR and replacing files.
- **Full Update Protocol Logging (`UPDATE`) & One-Click Copy**: Recorded the entire update lifecycle — platform checks, GitHub discovery, HTTP attempts, download progress milestones, SHA-256 verification, PowerShell `Prepare`/`Install` steps, rollbacks, and worker diagnostics — in the Error Logs window under the `UPDATE` protocol with 64 KiB retention and a toolbar **Copy** button.
- **Downgrade Support (`-downgrade`) & Updater Hardening**: Added the `-downgrade` / `--downgrade` startup flag with an amber rollback header in What's New, fixed PowerShell `ExecutionPolicy` blocks and `*~RF*.TMP` leftovers, added HTTP `416` recovery, ensured `rustls` crypto provider initialization, and unified updater diagnostics in English.

### Security
- **Automatic Vault Backup (`credentials.vault.bak`) & Lost-Carrier Recovery**: Automatically saves a verified backup before overwriting `credentials.vault.json`, adds a confirmed **Restore from backup** workflow, hardens key-file factor replacement against failed rollbacks, and allows recovering or switching to password-only mode when a removable USB key carrier is lost.
- **Encrypted Vault Transfer & Multi-Field Secret Editing**: Rebuilt Import & Export Connections dialogs (compact 75–250% DPI layouts across all 6 languages) with an optional **Include encrypted password vault backup** mode and pre-import validation; added multi-field copy/edit for secondary secrets (`Passphrase`, `RD Gateway`, AWS `Access Key ID`, `Session Token`) and key-file picker buttons in Vault.
- **Credential Migration, Flush-on-Exit & Secret Hardening**: Guaranteed queued vault writes flush cleanly on exit and lock, added automatic vault unlock prompts when launching saved S3, FTP/SFTP, SMB, or VNC sessions, migrated credentials cleanly when connection parameters or profile folders change, zeroized RD Gateway secrets, and prevented proxy unlock modal loops.

### Terminal
- **Live SSH CPU Telemetry**: Added lightweight idle-time `/proc/*` polling over the active SFTP channel with automatic recovery so the expandable SSH CPU chart populates quickly and continues updating while idle or inside full-screen tools.
- **SSH Emulation, PTY Modes & Quick-Menu Hints**: Configured POSIX PTY modes (`IUTF8`, `VERASE`, and fallback) with accurate initial viewport sizing, refined `vt100` cursor/wrap/mode handling (`xenl`, `DECAWM`, `IRM`, `1047`/`1048`), improved `Shift+Enter` and combining-character input, and added instant `1`–`9` hint bubbles when holding `Alt` / `Shift`.

### Interface
- **Standard Desktop File Picker & Image Viewer**: Rebuilt built-in file and folder dialogs with a Quick Access & Drives sidebar, clickable path breadcrumbs, Back/Forward/Up/Refresh/New Folder/Show Hidden controls, inline search, natural-sorted multi-column tables, and standard shortcuts; added Back/Forward, Places, search, and sortable columns to Image Viewer.
- **RDP Form, FTP/SFTP & Editor Refinements**: Combined RDP Server and Port on one row with clean `Tab` traversal, smart Save/Connect behavior, and async monitor detection; fixed FTP/SFTP direct `Local↔Remote` resume, Windows drive-letter paths, and FTPS expiry diagnostics; fixed instant scroll on `Enter`/`Shift+Enter` in Editor `Ctrl+F` Find and refreshed Sort A–Z / Paste icons.
- Synchronized with Fedora `6.37.0-1.fc45` from the same source tree.

## 6.37.0-1.fc45

Major reliability, security, and ergonomics release introducing a borderless pulsing update indicator, full Fedora update protocol logging and RPM 6.x fixes, automated password vault backups with Linux SmartCard PIN UI, live SSH CPU telemetry, and rebuilt desktop file and image dialogs.

### Updates & Platform
- **Borderless Pulsing Update Swarm & Restart Confirmation**: Replaced the framed update banner with a dense, organically pulsating cloud of faintly orange mutating symbols and bright foreground lettering (`0` boxes or borders), paired with a swirling progress vortex and a mandatory pre-restart confirmation dialog before closing QUASAR and upgrading packages.
- **Full Fedora Update Protocol Logging (`UPDATE`) & One-Click Copy**: Recorded the entire Fedora update lifecycle — `/etc/os-release`, RPM/DNF5/pkexec versions, polkit and `loginctl` session checks, download progress milestones, `rpm -K` / `rpm -qp` / `rpm -V` outputs, full `dnf5` logs, rollbacks, and worker diagnostics — in the Error Logs window under `UPDATE` with 64 KiB retention and a toolbar **Copy** button.
- **Fedora 45 RPM 6.x & Tokio Runtime Fixes**: Fixed the Tokio runtime context panic in `prepare_fedora` after RPM verification, verified candidate RPMs with `_pkgverify_level digest` and `POSIXLY_CORRECT` option ordering, added `-downgrade` (`dnf downgrade`), `SIGHUP` protection, `LC_ALL=C` `dnf5` diagnostics, and `rustls` crypto provider initialization.

### Security
- **Automatic Vault Backup (`credentials.vault.bak`) & Lost-Carrier Recovery**: Automatically saves a verified backup before overwriting `credentials.vault.json`, adds a confirmed **Restore from backup** workflow, hardens key-file factor replacement, and allows recovering or switching to password-only mode when a removable USB key carrier is lost.
- **Linux SmartCard GUI PIN & Secret Service Resilience**: Added a masked **SmartCard PIN** input in the locked vault dialog on Linux (passed directly to `pkcs11-tool` without disk storage), resolved Secret Service `Ambiguous` duplicate errors, and moved slow hardware/Argon2id factor setup out of the vault file lock.
- **Encrypted Vault Transfer, Multi-Field Editing & Credential Migration**: Rebuilt Import & Export Connections dialogs (75–250% DPI across all 6 languages) with optional encrypted vault backup, added multi-field secret copy/edit in Vault, guaranteed flush-on-exit, added unlock-on-connect for S3/FTP/SFTP/SMB/VNC, zeroized RD Gateway secrets, and prevented proxy modal loops.

### Terminal
- **Live SSH CPU Telemetry**: Added lightweight idle-time `/proc/*` polling over the active SFTP channel with automatic recovery so the expandable SSH CPU chart populates quickly and continues updating while idle or inside full-screen tools.
- **SSH Emulation, PTY Modes & Quick-Menu Hints**: Configured POSIX PTY modes (`IUTF8`, `VERASE`, and fallback) with accurate initial viewport sizing, refined `vt100` cursor/wrap/mode handling (`xenl`, `DECAWM`, `IRM`, `1047`/`1048`), improved `Shift+Enter` and combining-character input, and added instant `1`–`9` hint bubbles when holding `Alt` / `Shift`.

### Interface
- **Standard Desktop File Picker & Image Viewer**: Rebuilt built-in file and folder dialogs with a Quick Access & Drives sidebar, clickable path breadcrumbs, Back/Forward/Up/Refresh/New Folder/Show Hidden controls, inline search, natural-sorted multi-column tables, and standard shortcuts; added Back/Forward, Places, search, and sortable columns to Image Viewer.
- **Linux RDP, FTP/SFTP & Editor Refinements**: Added Linux RDP relative-mouse `Escape` release, X11 lock-key synchronization, single-row Server/Port layout, clean `Tab` traversal, and async monitor detection; fixed FTP/SFTP direct resume and FTPS expiry diagnostics; fixed instant scroll on `Enter`/`Shift+Enter` in Editor `Ctrl+F` Find and refreshed Sort A–Z / Paste icons.
- Synchronized with Windows `6.37.0.1` from the same source tree.

## 6.36.6.1

Fixed a Tokio runtime context panic during Fedora RPM update preparation and synchronized both platform releases from the same verified source tree.

### Updates & Platform
- **Safe Runtime Timeout Handling in Updater**: Wrapped updater timeout futures inside an `async` block entered by `Runtime::block_on` (`block_on_timeout`) with regression test coverage so `tokio::time::timeout` never panics outside an active Tokio reactor context.
- Synchronized with Fedora `6.36.6-1.fc45` from the same source tree.

## 6.36.6-1.fc45

Fixed the Fedora in-app update/downgrade failure caused by a Tokio runtime panic after RPM verification.

### Updates & Platform
- **Fixed Fedora RPM Update Preparation Panic**: Resolved the `there is no reactor running` panic in `prepare_fedora` right after `candidate.rpm` SHA-256 and `rpm -K` verification when querying and downloading the optional `recovery.rpm` package, by entering the Tokio runtime via `async` blocks before constructing `tokio::time::timeout` timers.
- Synchronized with Windows `6.36.6.1` from the same source tree.

## 6.36.5.1

Denser, more vividly pulsating orange-chaos update indicator and hardened updater worker panic capture with full live download/extraction logging.

### Interface
- **Denser Pulsating Orange Chaos Swarm**: Increased the floating update symbol cloud density (`320` symbols) and added synchronized global breathing, radial pulse waves, and warm text-glow pulsation while keeping the indicator completely borderless with zero plaques or boxes.

### Updates & Platform
- **Resilient Updater Worker & Full Panic Diagnostics**: Ensured the default `rustls` crypto provider is initialized before updater HTTP requests, shared the live update protocol trace across worker boundaries so download progress milestones and extraction/verification logs are never lost, and added `catch_unwind` panic capture with exact location and backtrace in the `UPDATE` Error Log.
- Synchronized with Fedora `6.36.5-1.fc45` from the same source tree.

## 6.36.5-1.fc45

Denser, more vividly pulsating orange-chaos update indicator and hardened Fedora updater worker with `rustls` crypto provider initialization and full live panic/download/extraction logging.

### Interface
- **Denser Pulsating Orange Chaos Swarm**: Increased the floating update symbol cloud density (`320` symbols) and added synchronized global breathing, radial pulse waves, and warm text-glow pulsation while keeping the indicator completely borderless with zero plaques or boxes.

### Updates & Platform
- **Resilient Fedora Updater Worker & Full Panic Diagnostics**: Ensured the default `rustls` crypto provider is initialized before updater HTTP requests, shared the live update protocol trace across worker boundaries so download progress milestones, `rpm -K` / `rpm -qp` verification, and extraction steps are never lost, and added `catch_unwind` panic capture with exact `file:line` location and backtrace in the `UPDATE` Error Log.
- Synchronized with Windows `6.36.5.1` from the same source tree.

## 6.36.4.2

Redesigned plaqueless orange-chaos update indicator with bright foreground lettering and full end-to-end update protocol logging in the Error Logs window.

### Interface
- **Plaqueless Orange Chaos Update Indicator**: Replaced the rectangular update card with an organic borderless cloud of faintly orange dynamically mutating symbols and bright high-contrast text floating directly on top (with zero boxes, pills, or borders across idle and download progress states).
- **One-Click Copy in Error Logs**: Added a toolbar **Copy** button in the Error Logs window so full protocol transcripts can be copied to the clipboard in a single click.

### Updates & Platform
- **Full Update Protocol Logging (`UPDATE`)**: Recorded the entire update lifecycle — platform checks, GitHub Releases discovery, HTTP attempts, download and SHA-256 verification, PowerShell `Prepare`/`Install` steps, rollbacks, and restart handoff — into the Error Logs window under the `UPDATE` protocol with expanded 64 KiB log retention and crash-safe cross-process handoff (`update-protocol.log`).
- Synchronized with Fedora `6.36.4-1.fc45` from the same source tree.

## 6.36.4-1.fc45

Redesigned plaqueless orange-chaos update indicator with bright foreground lettering and full cross-process Fedora update protocol logging in the Error Logs window.

### Interface
- **Plaqueless Orange Chaos Update Indicator**: Replaced the rectangular update card with an organic borderless cloud of faintly orange dynamically mutating symbols and bright high-contrast text floating directly on top (with zero boxes, pills, or borders across idle and download progress states).
- **One-Click Copy in Error Logs**: Added a toolbar **Copy** button in the Error Logs window so full protocol transcripts can be copied to the clipboard in a single click.

### Updates & Platform
- **Full Fedora Update Protocol Logging (`UPDATE`)**: Recorded the entire Fedora update lifecycle — `/etc/os-release`, RPM/DNF5/pkexec versions, polkit agent and `loginctl` session checks, GitHub discovery, download and SHA-256 verification, `rpm -K` / `rpm -qp` / `rpm -V` outputs, full `dnf5` logs, rollback attempts, and restart handoff — directly into the Error Logs window under the `UPDATE` protocol with expanded 64 KiB log retention (`update-protocol.log`).
- Synchronized with Windows `6.36.4.2` from the same source tree.

## 6.36.3.1

Redesigned borderless update indicator with pre-restart confirmation, compact desktop Import & Export Connections dialogs, and broad stability, security, and ergonomics fixes across Vault, RDP, FTP/SFTP, SSH, File Picker, Image Viewer, Text Editor, and Network Proxy.

### Updates & Platform
- **Borderless Pulsing Update Badge & Restart Confirmation**: Replaced the framed update indicator with a soft borderless pulsing orange badge and added a mandatory pre-restart confirmation dialog before closing QUASAR, replacing files, and relaunching.

### Interface
- **Redesigned Import & Export Connections Dialogs**: Rebuilt the connection transfer password, group selection, and confirmation dialogs with compact 75–250% DPI layouts across all 6 languages, secure password field handling, and pre-import profile validation before writing to the password vault.
- **File Picker, Image Viewer & Editor Find**: Improved File Picker and Image Viewer navigation/column behavior and fixed `Ctrl+F` Find-field `Enter`/`Shift+Enter` navigation in the text editor so the viewport scrolls immediately to the next or previous match.

### Security
- **Vault, RD Gateway & Proxy Secret Hardening**: Zeroized RD Gateway secrets cleanly, hardened vault backup/restore and migration state handling, cleared unsaved Network Proxy drafts and passwords when closing without saving, and ensured proxy bridge diagnostics keep credentials out of CLI environments.

### Bug Fixes
- **RDP, FTP/SFTP & SSH Reliability**: Added async RDP monitor detection, fixed FTP/SFTP direct resume/cleanup, Windows drive-letter paths, FTPS certificate expiry handling, and reconnect diagnostics, and refined SSH terminal/Bash/Zsh hook behavior.
- Synchronized with Fedora `6.36.3-1.fc45` from the same source tree.

## 6.36.3-1.fc45

Redesigned borderless update indicator with pre-restart confirmation, Fedora 45 RPM 6.x updater hardening, compact desktop Import & Export Connections dialogs, and cross-platform stability and security fixes.

### Updates & Platform
- **Borderless Pulsing Update Badge & Restart Confirmation**: Replaced the framed update indicator with a soft borderless pulsing orange badge and added a mandatory pre-restart confirmation dialog before closing QUASAR, replacing packages, and relaunching.
- **Fedora 45 RPM 6.x Updater Hardening**: Verified downloaded RPM packages with `_pkgverify_level digest`, enforced `POSIXLY_CORRECT` option ordering for `dnf5`/`rpm`, added resilient recovery package copying and `SIGHUP` protection during handoff, and unified technical updater diagnostics in English.

### Interface
- **Redesigned Import & Export Connections Dialogs**: Rebuilt the connection transfer password, group selection, and confirmation dialogs with compact 75–250% DPI layouts across all 6 languages, secure password field handling, and pre-import profile validation before writing to the password vault.
- **File Picker, Image Viewer & Editor Find**: Improved File Picker and Image Viewer navigation/column behavior and fixed `Ctrl+F` Find-field `Enter`/`Shift+Enter` navigation in the text editor so the viewport scrolls immediately to the next or previous match.

### Security
- **Vault, RD Gateway & Proxy Secret Hardening**: Zeroized RD Gateway secrets cleanly, hardened vault backup/restore and migration state handling, cleared unsaved Network Proxy drafts and passwords when closing without saving, and ensured proxy bridge diagnostics keep credentials out of CLI environments.

### Bug Fixes
- **Linux RDP, FTP/SFTP & SSH Reliability**: Added Linux relative-mouse `Escape` release, X11 lock-key synchronization, and async monitor detection for RDP; fixed FTP/SFTP direct resume/cleanup, FTPS expiry handling, and reconnect diagnostics; and refined SSH terminal/Bash/Zsh hook behavior.
- Synchronized with Windows `6.36.3.1` from the same source tree.

## 6.36.2.1

Comprehensive password vault reliability, backup/recovery, and multi-protocol credential migration, alongside SSH terminal emulation/telemetry polish, desktop file and image dialogs, RDP form ergonomics, and updater rollback hardening.

### Security
- **Rollback-Safe Key-File Replacement & Lost-Carrier Recovery**: Hardened `credentials.vault.json` key-file factor replacement with Windows file-lock retries and strict SHA-256 verification before cleanup so newly created factor files are never deleted on a failed rollback. Replacing factors or switching back to password-only mode now succeeds even when a previously used removable USB drive is permanently lost, with a confirmed **Forget unavailable carrier** option in the vault banner.
- **Automatic Vault Backup (`credentials.vault.bak`) & Restore**: Automatically saves a verified backup of the previous encrypted vault envelope before overwriting `credentials.vault.json` and adds a confirmed **Restore from backup** workflow (preserving corrupted files as `.corrupt-*` for diagnostics) when a vault cannot be read.
- **Encrypted Vault Backup in Connection Transfer**: Added an explicit notice that standard JSON connection export excludes secrets, an optional **Include encrypted password vault backup** mode that preserves key/certificate bindings without writing plaintext secrets, and confirmation-based export/import when no vault has been created yet.
- **Non-Blocking Factor Provisioning & Cleaner Access Diagnostics**: Moved slow hardware key wrapping (`PIV` / `TPM`) and Argon2id derivation outside the `credentials.vault.lock` critical section, allowed `BUILTIN\Administrators` access on Windows recovery key files for OS reinstall recovery, and separated `NotFound`, `PermissionDenied`, and invalid-format factor errors.

### Bug Fixes
- **Flush Pending Vault Writes on Exit & Lock**: `App::on_exit` now drains queued proxy and vault writes via `flush_and_lock` and joins the worker thread cleanly; queued writes are no longer dropped by out-of-band lock requests, and write failures surface with a **Retry** button in the vault error banner.
- **Proxy Queue & Modal Loop Prevention**: Disabled proxy password saving when password, host, or user is empty, dropped empty queue items safely, and tied queued proxy saves to the vault cancellation epoch so closing the unlock modal never triggers an infinite popup loop.
- **Accurate Master Password Change Feedback**: Updating a remembered master password in the system credential manager now reports a clear post-commit warning instead of a false failure when the vault envelope on disk has already been re-encrypted.
- **Multi-Protocol Credential Migration & Whitespace Trimming**: Normalized leading/trailing whitespace in FTP/SFTP, S3, and SMB credential keys, fixed S3 in-place profile editing on rename/regroup, and added confirmed vault secret migration when connection parameters change across RDP, AWS S3, VNC, FTP/SFTP, SMB, and Proxy.
- **AI Key Sync & Concurrent OAuth Slot Merging**: Trimmed pasted AI API keys, propagated storage errors, prevented older or deleted vault keys from overwriting newer local AI key changes after unlock, and added lock timeouts with disjoint-slot merging in `ai-credentials-v2.json`.
- **Profile Folder Switch & Keyring Migration**: Migrated saved vault master passwords in the system credential manager alongside profile directory moves, warned before switching to an empty data folder without migrating an existing vault, skipped ephemeral `*.lock` files during profile migration, and fixed `--portable` override detection.
- **Unlock-on-Connect for S3, FTP/SFTP, SMB & VNC**: Launching saved S3, FTP/SFTP, SMB, or VNC cards while the vault starts locked now prompts to unlock the vault and fills saved credentials automatically (including legacy VNC keys).

### Terminal
- **SSH Emulation, PTY Modes & Live CPU Metrics**: Hardened `vt100` cursor clamping and terminal mode handling (`DECAWM`, `1047`/`1048`, `IND`/`NEL`/`CHT`/`CBT`/`HPR`/`VPR`), extended POSIX PTY mode encoding with two-step `IUTF8` fallback, refined `Shift+Enter` and combining-character input, added automatic `/proc` CPU metrics polling recovery, and improved `Alt`/`Shift` quick-menu hint bubbles.

### Updates & Platform
- **Downgrade Dialog & Transactional Updater Hardening**: Added a dedicated amber rollback emblem and titles in the What's New dialog for `-downgrade`, bounded the Matrix/vortex progress animation, added HTTP `416` range-error recovery and English diagnostics, and hardened Windows replacement retries with sibling process waits and obsolete-file cleanup.

### Interface
- **Multi-Field Copy & Edit in Vault**: Added field selectors for copying and editing secondary secrets (`Passphrase`, `RD Gateway`, AWS `Access Key ID`, and `Session Token`) directly in the vault record list and context menu without removing the primary password.
- **Key-File Picker & SSH Terminal Password Safeguards**: Added desktop file picker buttons next to vault key-file path fields, preserved SSH terminal password hints reliably even when profile names contain `  ·  `, and added overwrite confirmation for duplicate hints plus unlock-required notices when saving while locked.
- **Desktop File Picker, Image Viewer & RDP Ergonomics**: Added background Places/folder creation and Windows hidden-file handling in the file picker, added Back/Forward navigation, Places sidebar, search, and sortable columns to Image Viewer, refined RDP Server/Port layout, `Tab` traversal, and Save state, updated Sort A–Z / Paste icons, and preserved active SSH Explorer workspaces.
- Synchronized with Fedora `6.36.2-1.fc45` from the same source tree.

## 6.36.2-1.fc45

Comprehensive password vault reliability, backup/recovery, Linux SmartCard PIN UI, and Secret Service resilience, alongside SSH terminal emulation/telemetry polish, desktop file and image dialogs, RDP form ergonomics, and updater rollback hardening.

### Security
- **Rollback-Safe Key-File Replacement & Lost-Carrier Recovery**: Hardened `credentials.vault.json` key-file factor replacement with strict SHA-256 verification before cleanup so newly created factor files are never deleted on a failed rollback. Replacing factors or switching back to password-only mode now succeeds even when a previously used removable USB drive is permanently lost, with a confirmed **Forget unavailable carrier** option in the vault banner.
- **Automatic Vault Backup (`credentials.vault.bak`) & Restore**: Automatically saves a verified backup of the previous encrypted vault envelope before overwriting `credentials.vault.json` and adds a confirmed **Restore from backup** workflow (preserving corrupted files as `.corrupt-*` for diagnostics) when a vault cannot be read.
- **Encrypted Vault Backup in Connection Transfer**: Added an explicit notice that standard JSON connection export excludes secrets, an optional **Include encrypted password vault backup** mode that preserves key/certificate bindings without writing plaintext secrets, and confirmation-based export/import when no vault has been created yet.
- **Linux SmartCard GUI PIN & Secret Service Hardening**: Added a masked **SmartCard PIN** input in the locked vault dialog on Linux (passed directly to `pkcs11-tool` child environments without writing to disk), resolved `Error::Ambiguous` Secret Service duplicates in Linux `dpapi`, and moved slow hardware/Argon2id factor setup outside `credentials.vault.lock`.

### Bug Fixes
- **Flush Pending Vault Writes on Exit & Lock**: `App::on_exit` now drains queued proxy and vault writes via `flush_and_lock` and joins the worker thread cleanly; queued writes are no longer dropped by out-of-band lock requests, and write failures surface with a **Retry** button in the vault error banner.
- **Proxy Queue & Modal Loop Prevention**: Disabled proxy password saving when password, host, or user is empty, dropped empty queue items safely, and tied queued proxy saves to the vault cancellation epoch so closing the unlock modal never triggers an infinite popup loop.
- **Accurate Master Password Change Feedback**: Updating a remembered master password in Secret Service now reports a clear post-commit warning instead of a false failure when the vault envelope on disk has already been re-encrypted.
- **Multi-Protocol Credential Migration & Whitespace Trimming**: Normalized leading/trailing whitespace in FTP/SFTP, S3, and SMB credential keys, fixed S3 in-place profile editing on rename/regroup, and added confirmed vault secret migration when connection parameters change across RDP, AWS S3, VNC, FTP/SFTP, SMB, and Proxy.
- **AI Key Sync & Concurrent OAuth Slot Merging**: Trimmed pasted AI API keys, propagated storage errors, prevented older or deleted vault keys from overwriting newer local AI key changes after unlock, and added lock timeouts with disjoint-slot merging in `ai-credentials-v2.json`.
- **Profile Folder Switch & Keyring Migration**: Migrated saved vault master passwords in Secret Service alongside profile directory moves, aligned canonicalized/legacy profile paths in Linux `dpapi`, warned before switching to an empty data folder without migrating an existing vault, skipped ephemeral `*.lock` files during profile migration, and fixed `--portable` override detection.
- **Unlock-on-Connect for S3, FTP/SFTP, SMB & VNC**: Launching saved S3, FTP/SFTP, SMB, or VNC cards while the vault starts locked now prompts to unlock the vault and fills saved credentials automatically (including legacy VNC keys).

### Terminal
- **SSH Emulation, PTY Modes & Live CPU Metrics**: Hardened `vt100` cursor clamping and terminal mode handling (`DECAWM`, `1047`/`1048`, `IND`/`NEL`/`CHT`/`CBT`/`HPR`/`VPR`), extended POSIX PTY mode encoding with two-step `IUTF8` fallback, refined `Shift+Enter` and combining-character input, added automatic `/proc` CPU metrics polling recovery, and improved `Alt`/`Shift` quick-menu hint bubbles.

### Updates & Platform
- **Downgrade Dialog & Fedora Updater Hardening**: Added a dedicated amber rollback emblem and titles in the What's New dialog for `-downgrade`, bounded the Matrix/vortex progress animation, added HTTP `416` range-error recovery and English diagnostics, and enforced `LC_ALL=C` locale isolation for `dnf5` upgrade/downgrade diagnostics.

### Interface
- **Multi-Field Copy & Edit in Vault**: Added field selectors for copying and editing secondary secrets (`Passphrase`, `RD Gateway`, AWS `Access Key ID`, and `Session Token`) directly in the vault record list and context menu without removing the primary password.
- **Key-File Picker & SSH Terminal Password Safeguards**: Added desktop file picker buttons next to vault key-file path fields, preserved SSH terminal password hints reliably even when profile names contain `  ·  `, and added overwrite confirmation for duplicate hints plus unlock-required notices when saving while locked.
- **Desktop File Picker, Image Viewer & RDP Ergonomics**: Added background Places/folder creation in the file picker, added Back/Forward navigation, Places sidebar, search, and sortable columns to Image Viewer, refined RDP Server/Port layout, `Tab` traversal, and Save state, updated Sort A–Z / Paste icons, and preserved active SSH Explorer workspaces.
- Synchronized with Windows `6.36.2.1` from the same source tree.

## 6.36.1.1

Redesigned Matrix/vortex update badge, resilient Windows updater with `-downgrade` testing support, live SSH CPU telemetry, SSH PTY input fixes, standard desktop file dialogs, and RDP form refinements.

### New Features
- **Downgrade Testing Flag (`-downgrade` / `--downgrade`)**: Added a startup CLI flag alongside `-setup` that locates the immediately previous release version (one version lower than the running build), displays the update banner, and performs a full download and rollback-safe downgrade.
- **Matrix Swarm & Vortex Update Badge**: Redesigned the in-app update banner with a dense dim-orange Brownian-motion Matrix symbol swarm behind bright high-contrast version lettering and a swirling orange vortex indicator for download and extraction progress.

### Terminal
- **Live SSH CPU Telemetry**: Added lightweight idle-time `/proc/stat`, `/proc/loadavg`, `/proc/meminfo`, and `/proc/uptime` polling over the active SFTP channel (plus faster shell-hook cadence and `ZSH_HOOK` metrics) so the expandable SSH CPU chart populates within seconds and continues updating while idle or inside interactive programs.
- **SSH PTY Input & Alignment Fixes**: Configured RFC 8160 `IUTF8` and `VERASE` PTY modes on built-in SSH connections, passed the real viewport dimensions before shell startup, fixed `vt100` pending-wrap (`xenl`) cursor math and `CSI 4 h` / `CSI 4 l` insert mode (IRM), and bounded local-echo backspace so typed backspaces can never erase server output.
- **Quick-Menu Discoverability & Hint Bubbles**: Updated hover tooltips on the Command History toolbar button and the SSH context menu Passwords item to mention holding `Alt` / `Shift`, and added immediate adjacent hint bubbles when the `Alt` / `Shift` quick menus appear telling the user to press a number key (`1`–`9`).

### Interface
- **Standard Desktop File & Folder Dialogs**: Rebuilt the built-in file/folder picker with a Quick Access & Drives sidebar, clickable path breadcrumbs, Back/Forward/Up/Refresh/New Folder/Show Hidden toolbar controls, inline search, natural-sorted multi-column Details table (`Name`, `Modified`, `Size`), bottom file-type filter combo, and standard keyboard shortcuts; added clickable breadcrumbs to Image Viewer.
- **RDP Form & Session Improvements**: Placed Server and Port on a single row, ensured clean `Tab` traversal across all controls without disabled-widget traps, disabled Save when a profile has no unsaved edits, skipped redundant re-saves/prompts on Connect when credentials are already stored, and disabled SSH Explorer while an RDP tab is active.
- **Saved Connections & Editor Icons**: Renamed list transfer tooltips to **Export connection list** and **Import connection list**, removed the redundant **SSH import and export** and **Tab state** toolbar icons from Saved Connections, redrew the Sort A–Z / Z–A icon with clear `A`/`Z` letters and direction arrow, and updated the text editor Paste button to a standard clipboard+document icon.

### Bug Fixes
- **Windows Updater Reliability & English Diagnostics**: Fixed transient GitHub API HTTP/2 and proxy request errors with HTTP/1.1 keep-alive disabled plus system-proxy/direct retries, bypassed Windows PowerShell Group Policy `ExecutionPolicy` script-file blocks (`UnauthorizedAccess`) via an inline UTF-8 `[scriptblock]::Create` launcher with OEM/UTF-8 decoding, and unified technical updater error diagnostics in English.
- Synchronized with Fedora `6.36.1-1.fc45` from the same source tree.

## 6.36.1-1.fc45

Redesigned Matrix/vortex update badge, `-downgrade` testing support with `dnf downgrade`, live SSH CPU telemetry, SSH PTY input fixes, standard desktop file dialogs, and RDP form refinements.

### New Features
- **Downgrade Testing Flag (`-downgrade` / `--downgrade`)**: Added a startup CLI flag alongside `-setup` that locates the immediately previous Fedora RPM release (one version lower than the running build), displays the update banner, and runs `dnf downgrade` with matching rollback support.
- **Matrix Swarm & Vortex Update Badge**: Redesigned the in-app update banner with a dense dim-orange Brownian-motion Matrix symbol swarm behind bright high-contrast version lettering and a swirling orange vortex indicator for download and extraction progress.

### Terminal
- **Live SSH CPU Telemetry**: Added lightweight idle-time `/proc/stat`, `/proc/loadavg`, `/proc/meminfo`, and `/proc/uptime` polling over the active SFTP channel (plus faster shell-hook cadence and `ZSH_HOOK` metrics) so the expandable SSH CPU chart populates within seconds and stays updated while idle or running full-screen tools.
- **SSH PTY Input & Alignment Fixes**: Configured RFC 8160 `IUTF8` and `VERASE` PTY modes on built-in SSH connections, passed the real viewport dimensions before shell startup, fixed `vt100` pending-wrap (`xenl`) cursor math and `CSI 4 h` / `CSI 4 l` insert mode (IRM), and bounded local-echo backspace so typed backspaces cannot erase server output.
- **Quick-Menu Discoverability & Hint Bubbles**: Updated hover tooltips on the Command History toolbar button and the SSH context menu Passwords item to mention holding `Alt` / `Shift`, and added immediate adjacent hint bubbles when the `Alt` / `Shift` quick menus appear prompting the user to press a digit (`1`–`9`).

### Interface
- **Standard Desktop File & Folder Dialogs**: Rebuilt the built-in file/folder picker with a Quick Access & Drives sidebar, clickable path breadcrumbs, Back/Forward/Up/Refresh/New Folder/Show Hidden toolbar controls, inline search, natural-sorted multi-column Details table (`Name`, `Modified`, `Size`), bottom file-type filter combo, and standard keyboard shortcuts; added clickable breadcrumbs to Image Viewer.
- **RDP Form & Session Improvements**: Placed Server and Port on a single row, ensured clean `Tab` traversal across all controls without disabled-widget traps, disabled Save when a profile has no unsaved edits, skipped redundant re-saves/prompts on Connect when credentials are already stored, and disabled SSH Explorer while an RDP tab is active.
- **Saved Connections & Editor Icons**: Renamed list transfer tooltips to **Export connection list** and **Import connection list**, removed the redundant **SSH import and export** and **Tab state** toolbar icons from Saved Connections, redrew the Sort A–Z / Z–A icon with clear `A`/`Z` letters and direction arrow, and updated the text editor Paste button to a standard clipboard+document icon.

### Bug Fixes
- **Updater HTTP Reliability & English Diagnostics**: Added HTTP/1.1 connection hardening and proxy/direct retries for GitHub Releases API discovery and downloads, and unified technical updater diagnostics in English.
- Synchronized with Windows `6.36.1.1` from the same source tree.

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
- **Cross-Module Stability, Connection Resilience & Diagnostics**: Fixed Windows Unicode key/`known_hosts` paths in `libssh2`, RDP Windows `WinClipboard` STA threading and channel isolation, VNC VeNCrypt TLS handshake/flush handling and extended RFB 3.8 negotiation, built-in browser proxy authentication (`407`), `vt100` terminal resize after fullscreen apps (`vim`/`nano`/`htop`), Connection Error Log IP sorting, Serial UTF-8 device validation, FTP/FTPS keepalive/TLS 1.3 reuse/resume, S3 multipart retry/abort diagnostics, AI Assistant OAuth Device Flow/token refresh and context limits, and Windows auto-updater rollback retries.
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
- **Cross-Module Stability, Connection Resilience & Error Diagnostics**: Fixed Windows Unicode key/`known_hosts` paths in `libssh2`, RDP Windows `WinClipboard` STA threading and channel isolation, VNC VeNCrypt TLS handshake/flush handling and extended RFB 3.8 negotiation, built-in browser proxy authentication (`407`), `vt100` terminal resize after fullscreen apps (`vim`/`nano`/`htop`), Connection Error Log IP sorting, Serial UTF-8 device validation, FTP/FTPS keepalive/TLS 1.3 reuse/resume, S3 multipart retry/abort diagnostics, AI Assistant OAuth Device Flow/token refresh/context byte limits/security checks, Network Topology/Map/Ping Monitor diagnostics, and Windows auto-updater rollback retries.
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
- **GNOME / Wayland & X11 Drag-and-Drop Fixes**: Fixed bidirectional Drag & Drop between GNOME Files and QUASAR's SSH Explorer and File Manager — draining the Wayland socket before `start_drag` so Mutter accepts pointer serials, using POSIX `pipe()` for `wl_data_offer.receive`, supporting `text/uri-list` and `x-special/gnome-copied-files`, emitting live `HoveredFile` highlights, retaining staged remote files on X11, fixing XWayland detection, and showing clear inline error banners and localized notifications.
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

- **SSH Explorer & File Manager Drag-and-Drop and Error Feedback**: Fixed GNOME/Wayland and X11 drag-and-drop between OS file managers and QUASAR's SSH Explorer and File Manager panels — draining the Wayland socket before starting outgoing drags so Mutter accepts pointer serials, using POSIX `pipe()` for `wl_data_offer.receive`, supporting `text/uri-list` and `x-special/gnome-copied-files`, emitting live `HoveredFile` highlights, retaining staged remote files during asynchronous X11 transfers, and fixing XWayland backend detection. Added dismissible error banners and localized notifications for transfer, virtual-URI, and disconnected-panel drops.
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

- Added native bi-directional Wayland drag-and-drop between QUASAR (SSH Explorer and File Manager) and desktop applications such as OS file managers and web browsers (`text/uri-list` and `x-special/gnome-copied-files`).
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

## 6.17.4.1

- Восстановление обычных окон учитывает минимальный размер формы. Если окно целиком не помещается, оно открывается по центру рабочей области.

## 6.17.4-1.fc45

- В GNOME Wayland диалоги подтверждения привязаны к окнам, из которых были открыты. Подтверждение остаётся поверх окна-владельца и блокирует действия в других окнах QUASAR до ответа.
- Размещением обычных окон в сеансе GNOME Wayland управляет Mutter.

## 6.17.3.2

- Обычные окна при первом открытии центрируются в рабочей области монитора. При повторном открытии восстанавливаются размер и позиция. Если окно не помещается на экране, оно открывается по центру доступной рабочей области.
- Запросы облачной OAuth2/AAD-авторизации для RDP и восстановления вкладок блокируют взаимодействие с другими окнами QUASAR до закрытия диалога.
- В сохранённых SSH-подключениях один щелчок выделяет запись, двойной щелчок запускает подключение.
- Пока открыт запрос подтверждения, попытка закрыть другое окно QUASAR оставляет запрос на экране.

## 6.17.3-1.fc45

- Обычные окна восстанавливают сохранённый размер. В сеансе GNOME Wayland положение окна определяет оконный менеджер.
- Запрос восстановления вкладок блокирует взаимодействие с другими окнами QUASAR до закрытия диалога.
- В сохранённых SSH-подключениях один щелчок выделяет запись, двойной щелчок запускает подключение.
- Пока открыт запрос подтверждения, попытка закрыть другое окно QUASAR оставляет запрос на экране.

## 6.17.2.1

- При подключении по SSH с запертым хранилищем паролей сначала запрашивается только открытие хранилища, а диалог ввода пароля к серверу не открывается одновременно с ним.
- После успешной разблокировки хранилища сохранённый пароль подставляется автоматически без показа лишнего диалога; если открытие хранилища отменено или подходящий пароль в нём не найден, открывается запрос пароля к серверу.

## 6.17.2-1.fc45

- При подключении по SSH с запертым хранилищем паролей сначала запрашивается только открытие хранилища, а диалог ввода пароля к серверу не открывается одновременно с ним.
- После успешной разблокировки хранилища сохранённый пароль подставляется автоматически без показа лишнего диалога; если открытие хранилища отменено или подходящий пароль в нём не найден, открывается запрос пароля к серверу.

## 6.17.1.1

- Уведомление о доступном обновлении оформлено в виде крупного пульсирующего бабла 3:2 с иконкой и заголовком в правом нижнем углу главного окна.
- Сообщения об отмене или ошибке обновления отображаются во встроенном модальном оверлее поверх главного окна (и с флагом поверх окон для системного диалога Windows), поэтому не уходят под окно QUASAR.
- Исправлено наследование переменных статуса обновления при перезапуске и различение отмены авторизации и ошибки установки.

## 6.17.1-1.fc45

- Уведомление о доступном обновлении оформлено в виде крупного пульсирующего бабла 3:2 с иконкой и заголовком в правом нижнем углу главного окна.
- Сообщения об отмене или ошибке обновления (включая отмену запроса прав `pkexec`) отображаются во встроенном модальном оверлее поверх главного окна, а при активном модальном окне в Linux основной экран затемняется и возвращает фокус диалогу по клику.
- Исправлено наследование `QUASAR_UPDATE_FAILED` после предыдущей ошибки/отмены: успешное обновление больше не показывает ложное сообщение о сбое.

## 6.17.0.1

- При сохранении удалённых системных файлов по SFTP сначала выполняется обычная запись, затем автоматическая попытка беспарольного `sudo` (включая `sudo -n sh` с PTY и `sudo -n su root`) с исправленным чтением прав доступа `stat` в Linux; ввод пароля `root` запрашивается только при отказе беспарольного повышения прав.
- На Linux (GNOME) окна QUASAR используют единый идентификатор `codebase` для корректной привязки иконки в доке; повторный запуск активирует существующее окно вместо открытия дубликата, а второе окно запускается явно через действие «Новое окно» (`--new-window`).
- На GNOME учтены размеры панели и дока: начальный размер, разворачивание и кнопка полноэкранного режима не перекрывают док GNOME.
- В текстовом редакторе добавлено изменение размера шрифта сочетаниями `Ctrl +` / `Ctrl -` / `Ctrl 0` и колесом мыши с зажатым `Ctrl` без масштабирования остального интерфейса.
- В инструменте Ping добавлены импорт адресов из CSV/TXT, экспорт результатов в CSV со статусом `Success`/`Fail`, преобразование адресов в имена (`-a`) и задание количества пакетов (`-n`).
- В левой панели навигации главного окна иконка «Настройки» получила отступ от разделителя.

## 6.17.0-1.fc45

- При сохранении удалённых системных файлов по SFTP сначала выполняется обычная запись, затем автоматическая попытка беспарольного `sudo` (включая `sudo -n sh` с PTY и `sudo -n su root`) с исправленным чтением прав доступа `stat` в Linux; ввод пароля `root` запрашивается только при отказе беспарольного повышения прав.
- На Linux (GNOME) окна QUASAR используют единый идентификатор `codebase` для корректной привязки иконки в доке; повторный запуск активирует существующее окно вместо открытия дубликата, а второе окно запускается явно через действие «Новое окно» (`--new-window`).
- На GNOME учтены размеры панели и дока: начальный размер, разворачивание и кнопка полноэкранного режима не перекрывают док GNOME.
- В текстовом редакторе добавлено изменение размера шрифта сочетаниями `Ctrl +` / `Ctrl -` / `Ctrl 0` и колесом мыши с зажатым `Ctrl` без масштабирования остального интерфейса.
- В инструменте Ping добавлены импорт адресов из CSV/TXT, экспорт результатов в CSV со статусом `Success`/`Fail`, преобразование адресов в имена (`-a`) и задание количества пакетов (`-n`).
- В левой панели навигации главного окна иконка «Настройки» получила отступ от разделителя.

## 6.16.0.2

- Оранжевая плашка внизу главного экрана показывает новую версию QUASAR для текущей платформы.
- Обновление требует согласия и отдельного подтверждения при открытых подключениях. После установки QUASAR перезапускается.
- Windows обновляет комплект в папке запуска. Fedora устанавливает RPM через DNF. Оба сценария готовят восстановление прежней версии.
- Исправлены зависания главного и дочерних окон в GNOME Wayland при отрисовке, работе буфера обмена и настройках оформления.
- Несколько экземпляров QUASAR могут работать с одним профилем без постоянной блокировки хранилища паролей.
- Изменения профилей подключений, макросов, оформления и языка подхватываются в других открытых экземплярах QUASAR.

## 6.16.0.1

- Оранжевая плашка внизу главного экрана показывает новую версию QUASAR для текущей платформы.
- Обновление требует согласия и отдельного подтверждения при открытых подключениях. После установки QUASAR перезапускается.
- Windows обновляет комплект в папке запуска. Fedora устанавливает RPM через DNF. Оба сценария готовят восстановление прежней версии.
- Исправлены зависания главного и дочерних окон в GNOME Wayland при отрисовке, работе буфера обмена и настройках оформления.
- Несколько экземпляров QUASAR могут работать с одним профилем без постоянной блокировки хранилища паролей.
- Изменения профилей подключений, макросов, оформления и языка подхватываются в других открытых экземплярах QUASAR.

## 6.16.0-1.fc45

- Оранжевая плашка внизу главного экрана показывает новую версию QUASAR для текущей платформы.
- Обновление требует согласия и отдельного подтверждения при открытых подключениях. После установки QUASAR перезапускается.
- Windows обновляет комплект в папке запуска. Fedora устанавливает RPM через DNF. Оба сценария готовят восстановление прежней версии.
- Исправлены зависания главного и дочерних окон в GNOME Wayland при отрисовке, работе буфера обмена и настройках оформления.
- Несколько экземпляров QUASAR могут работать с одним профилем без постоянной блокировки хранилища паролей.
- Изменения профилей подключений, макросов, оформления и языка подхватываются в других открытых экземплярах QUASAR.

## 6.15.1.2

- Белый номер выпуска рядом с надписью QUASAR целиком виден даже в самом узком главном окне.

## 6.15.1.1

- Номер установленного выпуска теперь виден рядом с надписью QUASAR в шапке главного окна.

## 6.15.1-1.fc45

- Белый номер выпуска рядом с надписью QUASAR целиком виден даже в самом узком главном окне.

## 6.15.0.2

- У шагов языка и темы разная высота. Кнопка «Выбрать» находится под содержимым, а компактный предпросмотр темы вмещается без прокрутки.
- Главное окно восстанавливает обычный размер, развёрнутый и полноэкранный режимы. При смене монитора окно подгоняется под доступную область экрана.
- В шапке главного окна появилась кнопка входа в полноэкранный режим и выхода из него.
- Полосы прокрутки форм, включая редактор, используют общую тёмно-серую палитру.
- Флажки «Следовать за терминалом» и открытия файлового менеджера после подключения перенесены в правую панель формы SSH.
- Формы подключения блокируют главное окно QUASAR и остаются позади других приложений, когда те активны.
- Режимы шлюза RDP сгруппированы как вкладки в левой панели. Поля шлюза показаны на вкладках, которые его используют.

## 6.15.0-2.fc45

- У шагов языка и темы разная высота. Кнопка «Выбрать» находится под содержимым, а компактный предпросмотр темы вмещается без прокрутки.
- GNOME восстанавливает сохранённый обычный размер, даже если компоновщик сначала автоматически разворачивает окно. Развёрнутый и полноэкранный режимы тоже восстанавливаются при запуске.
- В шапке главного окна появилась кнопка входа в полноэкранный режим и выхода из него.
- Полосы прокрутки форм, включая редактор, используют общую тёмно-серую палитру.
- Флажки «Следовать за терминалом» и открытия файлового менеджера после подключения перенесены в правую панель формы SSH.
- Формы подключения блокируют главное окно QUASAR и остаются позади других приложений, когда те активны.
- Режимы шлюза RDP сгруппированы как вкладки в левой панели. Поля шлюза показаны на вкладках, которые его используют.

## 6.15.0.1

- Шаги языка и темы в мастере «Внешний вид» открываются с разной высотой. Кнопка «Выбрать» находится сразу под содержимым и видна без прокрутки формы.
- Главное окно запоминает обычный размер, развёрнутый и полноэкранный режимы. При смене монитора окно подгоняется под доступную область экрана.
- В шапке главного окна появилась кнопка входа в полноэкранный режим и выхода из него.
- Полосы прокрутки форм, включая редактор, используют общую тёмно-серую палитру.
- Флажки «Следовать за терминалом» и открытия файлового менеджера после подключения перенесены в правую панель формы SSH.
- Формы подключения блокируют главное окно QUASAR и остаются позади других приложений, когда те активны.
- Режимы шлюза RDP сгруппированы как вкладки в левой панели. Поля шлюза показаны на вкладках, которые его используют.

## 6.15.0-1.fc45

- Шаги языка и темы в мастере «Внешний вид» открываются с разной высотой. Кнопка «Выбрать» находится сразу под содержимым и видна без прокрутки формы.
- Главное окно запоминает обычный размер, развёрнутый и полноэкранный режимы. При смене монитора окно подгоняется под доступную область экрана.
- В шапке главного окна появилась кнопка входа в полноэкранный режим и выхода из него.
- Полосы прокрутки форм, включая редактор, используют общую тёмно-серую палитру.
- Флажки «Следовать за терминалом» и открытия файлового менеджера после подключения перенесены в правую панель формы SSH.
- Формы подключения блокируют главное окно QUASAR и остаются позади других приложений, когда те активны.
- Режимы шлюза RDP сгруппированы как вкладки в левой панели. Поля шлюза показаны на вкладках, которые его используют.

## 6.14.0.1

- В меню настроек остался один пункт «Внешний вид» для мастера языка и темы.
- Одиночный и двойной щелчок по ядру Квазара больше не меняют анимацию.
- Под выбором языка появился сохраняемый переключатель анимации мастера и стартового экрана.
- На шаге темы кнопка «Выбрать» видна сразу. Прокручивается список тем.
- Главное окно открывается развёрнутым, если в таком виде его закрыли.
- Щелчок по команде истории вставляет её в текущий SSH-терминал для отправки по Enter.
- Крестик из истории команд убран. Список закрывается по Escape, повторному нажатию и щелчку снаружи.

## 6.14.0-1.fc45

- В меню настроек остался один пункт «Внешний вид» для мастера языка и темы.
- Одиночный и двойной щелчок по ядру Квазара больше не меняют анимацию.
- Под выбором языка появился сохраняемый переключатель анимации мастера и стартового экрана.
- На шаге темы кнопка «Выбрать» видна сразу. Прокручивается список тем.
- Главное окно открывается развёрнутым, если в таком виде его закрыли.
- Щелчок по команде истории вставляет её в текущий SSH-терминал для отправки по Enter.
- Крестик из истории команд убран. Список закрывается по Escape, повторному нажатию и щелчку снаружи.

## 6.13.0.1

- При выходе закрываются открытые и разорванные вкладки. Следующий запуск начинается без них.
- В списке последних 50 команд кнопка закрытия находится справа, команды выровнены слева, а список из более чем 15 команд прокручивается.
- Команда `sudo su` сохраняется в истории, если она была введена в распознанной оболочке и отобразилась в терминале.
- Размер шрифта SSH-терминала и SSH Explorer сохраняется отдельно для каждого подключения. Ctrl+колесо над SSH Explorer меняет его шрифт.
- Полное имя обрезанного файла или папки появляется при наведении рядом с SSH Explorer.
- Стрелки сворачивания пульсируют плавно. Пульсируют также кнопка скрытого SSH Explorer и кнопка доступной истории команд.
- Рассылка ввода появляется при нескольких открытых сеансах.
- Левый внутренний отступ SSH-терминала составляет два пикселя.
- Пункт «Внешний вид», первый запуск и ключ `-setup` открывают двухшаговый мастер языка и темы.

## 6.13.0-1.fc45

- При выходе закрываются открытые и разорванные вкладки. Следующий запуск начинается без них.
- В списке последних 50 команд кнопка закрытия находится справа, команды выровнены слева, а список из более чем 15 команд прокручивается.
- Команда `sudo su` сохраняется в истории, если она была введена в распознанной оболочке и отобразилась в терминале.
- Размер шрифта SSH-терминала и SSH Explorer сохраняется отдельно для каждого подключения. Ctrl+колесо над SSH Explorer меняет его шрифт.
- Полное имя обрезанного файла или папки появляется при наведении рядом с SSH Explorer.
- Стрелки сворачивания пульсируют плавно. Пульсируют также кнопка скрытого SSH Explorer и кнопка доступной истории команд.
- Рассылка ввода появляется при нескольких открытых сеансах.
- Левый внутренний отступ SSH-терминала составляет два пикселя.
- Пункт «Внешний вид», первый запуск и ключ `-setup` открывают двухшаговый мастер языка и темы.

## 6.12.0.2

- Ctrl+плюс, Ctrl+минус и Ctrl+колесо меняют размер шрифта текущего SSH-терминала.
- SSH-вкладка закрывается после завершения оболочки и после разрыва связи при перезагрузке по команде `reboot`.
- Правый щелчок в SSH-терминале сохраняет выделение и открывает меню «Копировать», «Вырезать», «Вставить».
- История SSH показывает введённые команды и при отсутствии интеграции с оболочкой. В увеличенном списке на обычном экране помещается не менее 15 строк.
- Кнопка добавления перенесена в список сохранённых подключений. В форме SSH улучшен обход клавишей Tab и добавлена проверка доступности порта.
- Стрелки сворачивания сохранённых подключений и SSH-проводника пульсируют в подключённой вкладке.

## 6.12.0-1.fc45

- Ctrl+плюс, Ctrl+минус и Ctrl+колесо меняют размер шрифта текущего SSH-терминала.
- SSH-вкладка закрывается после завершения оболочки и после разрыва связи при перезагрузке по команде `reboot`.
- Правый щелчок в SSH-терминале сохраняет выделение и открывает меню «Копировать», «Вырезать», «Вставить».
- История SSH показывает введённые команды и при отсутствии интеграции с оболочкой. В увеличенном списке на обычном экране помещается не менее 15 строк.

## 6.11.0-1.fc45

- Меню добавления подключений перенесено на панель «Сохр. подключения».
- В GNOME под Wayland высота диалогов подстраивается под содержимое.
- В форме SSH клавиша Tab обходит элементы левой колонки сверху вниз, затем переходит к правой колонке. В строках с несколькими полями обход идёт слева направо.
- Кнопка «Тест подключения» слева от сохранения проверяет доступность TCP-порта SSH.
- SSH-вкладка закрывается после завершения сеанса по команде `exit`, в том числе при отложенной вставке команды.
- В Fedora список сохранённых подключений и карта Квазара показывают доступность IPv4 по результату реального ICMP-запроса.
- Стрелки сворачивания списка подключений и SSH-проводника плавно пульсируют и смещаются влево во время сеанса.

## 6.10.4.2

- Форматирование XML совместимо со сборкой QUASAR на Fedora.

## 6.10.4.1

- Горизонтальные и вертикальные полосы прокрутки форм оформлены в тёмно-серых тонах, включая редактор файлов и окно восстановления хранилища.

## 6.10.3.1

- На шаге выбора языка движутся вытянутые карточки. На чёрном фоне серые символы меняются на месте, а полоса прокрутки скрыта.
- Список тем занимает высоту предпросмотра. Кнопка «Выбрать» расположена сразу под содержимым.
- Закрытие RDP-окна завершает его сеансы. При повторном запуске QUASAR открывается без прежних RDP-вкладок.
- Действующий сертификат с запомненным отпечатком для того же адреса и порта принимается автоматически.

## 6.10.2.1

- В RDP можно запомнить действующий сертификат при подключении по IP, даже если IP отсутствует в его именах. Сохранённый отпечаток применяется к тому же серверу и порту.
- После «Принять один раз» и «Запомнить сертификат» RDP продолжает подключение автоматически.
- В подключённом RDP команды отключения и Ctrl + Alt + Del доступны на компактной панели сеанса.
- Поле «Отправить текст» убрано из RDP.
- На экране RDP остаётся краткое сообщение об ошибке. Технические подробности доступны в журнале.
- Новая карточка RDP сохраняется сразу. При изменении существующей карточки показывается одно подтверждение. Сохранение пароля доступно отдельной командой.
- В мастере Appearance языки размещены на вращающейся орбите. Щелчок по языку сразу открывает выбор темы.
- На шаге выбора темы показаны компактный список и предпросмотр. Кнопка «Выбрать» сохраняет тему.
- Стрелки сворачивания панелей SSH сдвигаются влево и возвращаются каждые пять секунд.

## 6.10.1.1

- Полноэкранный режим RDP-вкладки теперь занимает весь экран, скрывая заголовок, вкладки и боковые панели QUASAR. Закладка управления остаётся поверх рабочего стола.
- В оконном RDP сведения о подключении и команды сеанса открываются по кнопке «Информация», освобождая место над удалённым рабочим столом.

## 6.10.0.1

- Запуск `QUASAR.exe -setup` открывает мастер выбора языка и цветовой палитры даже для уже настроенного профиля.

## 6.9.1.1

- В подключённом RDP-сеансе кнопки полноэкранных режимов доступны над удалённым рабочим столом.
- Верхняя закладка в полноэкранном RDP перетаскивается влево и вправо. При наведении доступны сворачивание окна, выход из полноэкранного режима и закрытие сеанса.

## 6.9.0.1

- Сессии удалённого рабочего стола RDP открываются вкладками в главном окне рядом с SSH и локальными терминалами.
- Поля ввода пароля, PIN смарт-карты и пароля шлюза RDP запрашиваются в модальном окне перед подключением.
- Настройки подключения RDP открываются в модальном окне поверх рабочей области.
- Увеличен стек рабочего потока RDP для исключения аварийного закрытия приложения при старте сеанса.
- На карте Квазара карточки с подтверждённым ответом выделяются зелёным шрифтом и рамкой с зелёным сигналом-импульсом туда и обратно, а карточки без ответа — оранжевым шрифтом и рамкой с односторонним сигналом от Квазара.

- «Сделать бэкап…» в файловых панелях и SSH Explorer сохраняет копии в `backups`, в том числе при перенаправленном домашнем каталоге Windows.
- Полоса копирования показывает суммарный ход передачи по байтам. Для отмены используются иконки.
- При открытом терминале стрелки сворачивания SSH Explorer и сохранённых подключений каждые 30 секунд ненадолго сдвигаются влево и возвращаются.
- Журнал RDP-трассировки доступен в каталоге профиля `rdp-traces` и пополняется во время подключения.
- «Создать дубликат...» в контекстном меню сохранённого подключения копирует все настройки в той же группе и сразу запускает копию. Для SSH, RDP, VNC и терминальных подключений открывается новая вкладка.
- Копии S3-подключений используют уже сохранённые ключи доступа исходного подключения.
- После входа через встроенный SSH убран повторный запрос о сохранении пароля.
- Двойной щелчок по Квазару запускает анимацию, если сохранённая карточка перекрывает ядро.
- Чтение сохранённого состояния паузы больше не задерживает запуск анимации Квазара.
- Из верхней части настроек «Внешний вид» убрана отдельная строка Matrix с пятью образцами.
- Сохранённые подключения открываются одним щелчком. SSH Explorer доступен и открывается после входа. Эти параметры больше не дублируются переключателями в настройках.
- Шрифты терминала выбираются в разделе «Внешний вид» под палитрой. Названия установленных шрифтов показаны соответствующими начертаниями.
- Язык интерфейса вынесен в первый пункт меню настроек перед «Внешним видом».
- Линии между Квазаром и карточками подключений утолщены до 3 логических точек.
- Квазар проверяет доступность видимых серверов раз в 10 секунд. Серые рамки показывают ожидание, зелёный сигнал возвращается после ответа, а оранжевый идёт только к серверу без ответа.
- Первый шаг мастера стал компактнее. Выбор языка расположен справа.

### Удалённый рабочий стол

- В форме RDP домен и имя пользователя расположены на одной строке, пароль — сразу под ними.
- Импорт .rdp, сохранение и обычное подключение доступны в одном ряду. Специальные режимы запуска, экспорт и действия с паролями собраны в меню «Ещё».
- Escape оставляет рабочие окна RDP, RemoteApp и VNC открытыми. В RDP клавиша передаётся удалённому рабочему столу при фокусе на холсте в режиме управления.
- В форме подключения можно прокрутить список до нижних полей и кнопок импорта и подключения при масштабе до 250%.
- После разблокировки хранилища пароль шлюза подставляется в подходящие отключённые вкладки RDP. Изменение пароля шлюза сохраняет основное поле пароля пустым, если оно было пустым.
- Диалог разблокировки хранилища открывается поверх окна RDP, в том числе в полноэкранном режиме, и возвращает управление этому окну после закрытия.
- RDP проверяет сертификат HTTPS-прокси до отправки запроса CONNECT.
- После клика по холсту первое нажатие Escape передаётся удалённому компьютеру и при включённой поддержке пера.
- Горизонтальная прокрутка передаётся серверу RDP, когда сервер объявляет её поддержку.
- Ожидание подтверждения нового размера рабочего стола не задерживает сообщения геолокации, камеры и WebAuthn.
- Исправлена обработка команд вспомогательного TLS-подключения. Пока оно ждёт решения по сертификату, основной сеанс может получать кадры и передавать клавиатурный ввод.

## 6.8.0.1

- «Сделать бэкап…» копирует выбранный файл или папку в домашнюю папку `backups` на этом компьютере с датой и суффиксом `-BAK`.
- Внизу файлового менеджера и SSH Explorer отображается ход копирования.
- SSH-редактор пробует сохранить через sudo при отказе в записи. Если нужны другие права, можно ввести имя и пароль пользователя в модальном окне.
- В списке последних 50 SSH-команд у каждой строки есть кнопка копирования в буфер обмена.
- «+» над вкладками повторно использует пароль исходного SSH-сеанса при открытии второй вкладки, если пароль был введён в QUASAR.
- На шаге оформления мастер первого запуска показывает список тем слева, образец справа и палитру под ними.
- Кнопки «Далее» и «Готово» в мастере первого запуска расположены справа на отдельной нижней панели.
- Двойной щелчок по Квазару возобновляет анимацию стартового экрана.

## 6.7.2.1

- Отмена разблокировки хранилища отменяет ожидающую попытку подключения SSH.
- Каждая вкладка SSH запоминает видимость своего проводника.
- История SSH показывает последние 50 команд в прокручиваемом списке с подсказкой слева.

## 6.7.1.1

- Нижняя строка SSH показывает все подписи и показатели светло-серым на тёмно-сером фоне.
- Сохранённые подключения и SSH Explorer сворачиваются стрелками в своих заголовках. На левой полосе подсвечена иконка каждой свёрнутой панели.

## 6.7.0.1

- Новое подключение можно сохранить одним нажатием.
- Для мастер-пароля разрешена любая непустая длина.
- Панель состояния SSH выделена цветом.
- Меню настроек открывается вверх и прокручивается на небольших экранах.
- При отказе в записи через SFTP редактор пробует sudo без пароля, затем при необходимости запрашивает пароль root в модальном окне.
- Правый щелчок в тексте открывает команды вырезания, копирования и вставки.
- При первом запуске можно выбрать язык и цветовую тему с предпросмотром.
- Сохранённые подключения и SSH Explorer можно независимо свернуть и развернуть кнопками слева.
- В RDP исправлены потеря ввода при смене режима окна и обработка изменения размера при возвращении в сеанс.

## 6.6.0.1

- Анимация стартового экрана включена по умолчанию. Явное отключение Квазара сохраняется между запусками.
- В контекстном меню сохранённого RDP-подключения появился пункт «Трейсинг». Он открывает подключение с диагностическим журналом, который QUASAR показывает в Блокноте после завершения.

## 6.5.2.1

- RDP ????????? ???????????? ?????????? ????? ??? ???????? ??????? ??? ????.
- ??? ?????????? RDP QUASAR ??????????? ?????????? ???????? ?????? ????? ??????, ???????? ???????????? ??????????.
- ? ??????? ????? ??????????? RDP-??????, ? ??????? ????? ??????? ??????????? ?????? ????? ????????? ???????.

## 6.5.1.1

- Квазар и цифровой дождь на стартовом экране повторяют траектории, палитру и свечение HTML-прототипа.
- Переключение плоскостей использует перспективный поворот с плавным исчезновением и появлением карточек.
- Наведение на карточку увеличивает её по кривой HTML-прототипа и запускает световую полосу.
- По связям между карточками и квазаром бегут световые импульсы, а при выборе карточки расходится кольцо.

## 6.5.0.1

- На стартовом экране появилась карта сохранённых подключений с квазаром, цифровым дождём, поиском по имени и адресу и переключением плоскостей.
- Карточки увеличиваются при наведении и запускают сохранённое подключение двойным щелчком.
- Позиции карточек автоматически сохраняются после перетаскивания и восстанавливаются при следующем запуске.
- Со стартового экрана убраны вводные надписи и плашки локального терминала, SSH и передачи файлов.

## 6.4.1.1

- Исправлен порядок закрытия полноэкранного окна RDP. Оно дожидается выхода из полноэкранного режима перед закрытием, а QUASAR завершает подключение и остаётся открытым.
- Кнопка «Добавить подключение» выровнена по соседней кнопке левой панели.
- Кнопка «Инструменты» выровнена по соседней кнопке левой панели.

## 6.4.0.1

- Устранён сбой при закрытии полноэкранной RDP-сессии. Приложение освобождает поверхности DXGI/wgpu до уничтожения окна, обрабатывает изменение размера во время закрытия и штатно отключает активный RDP-транспорт.
- Добавлена настройка открытия сохранённых подключений одним кликом.
- История команд SSH сохраняется между сеансами с фильтрацией секретов и доступна в боковой панели.
- Список подключений остаётся видимым, а панель SFTP можно скрывать и настраивать отдельно.
- На стартовом экране появилась «Матрица серверов» с подключением по клику.
- На левой панели навигации появилась кнопка журнала ошибок.
- В строке состояния SSH отображаются имя хоста, IP-адрес и мини-график загрузки ЦП.
- Выпадающее меню на панели терминала показывает полный список макросов.
- Макросы можно экспортировать и импортировать через буфер обмена.
- ИИ-помощник сообщает, когда команда отклонена политикой безопасности.
- ИИ-помощник поддерживает проверку кода возврата `$?`.

## 6.3.3.2

- RD CleanPath соблюдает настройки глобального прокси.
- Исправлена структура ответа `ICMP_ECHO_REPLY32` в Ping Monitor на Windows x64.
- Подключение к S3 сохраняет существующие учётные данные в хранилище и в `s3-profiles.json`.
- Удалены лишние запросы `MLSD` при удалении файлов по FTP.
- Исправлена рассинхронизация FTP при истечении времени ожидания отмены.
- Автоматический режим ИИ-помощника сохраняет кэш при объединении сообщений пользователя.
- Устранено покадровое копирование экрана для ИИ-помощника.
- Исправлены колебания размеров окон при автоматической подгонке.
- Исправлена вёрстка форм S3, RDP, SMB и хранилища паролей.
- При частичном импорте подключений корректно отображаются ошибки.
