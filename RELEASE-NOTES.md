# QUASAR — история выпусков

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

## 6.17.4.1

- Восстановление обычных окон учитывает минимальный размер формы. Если окно целиком не помещается, оно открывается по центру рабочей области.

## 6.17.4-1.fc45

- В GNOME Wayland диалоги подтверждения привязаны к окнам, из которых были открыты. Подтверждение остаётся поверх окна-владельца и блокирует действия в других окнах QUASAR до ответа.
- Размещением обычных окон в сеансе GNOME Wayland управляет Mutter.

## 6.17.3.2

- Обычные окна при первом открытии центрируются в рабочей области монитора. При повторном открытии восстанавливаются размер и позиция. Если окно не помещается на экране, оно открывается по центру доступной рабочей области.
- Запросы авторизации Microsoft Entra для RDP и восстановления вкладок блокируют взаимодействие с другими окнами QUASAR до закрытия диалога.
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
- Copilot Auto сохраняет кэш при объединении сообщений пользователя.
- Устранено покадровое копирование экрана для ИИ-помощника.
- Исправлены колебания размеров окон при автоматической подгонке.
- Исправлена вёрстка форм S3, RDP, SMB и хранилища паролей.
- При частичном импорте подключений корректно отображаются ошибки.
