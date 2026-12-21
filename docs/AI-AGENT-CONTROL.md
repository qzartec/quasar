# QUASAR Terminal — AI Agent Control Technical Reference

This document specifies the four-level AI automation architecture implemented in QUASAR Terminal:

- **Level 1 — Structured Workspace & Terminal Control:** Authenticated local IPC, stdio MCP server (23 tools, 4 resources), and `ctl` CLI (14 subcommands).
- **Level 2 — Native Accessibility & Automation Tree:** AccessKit publishing to Windows UI Automation (UIA) and Linux AT-SPI2, plus a sanitized in-app `ui_tree` registry with locale-independent `automation_id` values across all 6 UI languages.
- **Level 3 — Set-of-Mark Redacted Screenshots:** On-demand visual capture (`ui_screenshot`) with opaque redaction of secret rects, exclusion of Vault/Auth windows, and numbered `[1]..[N]` markers for graphical canvases (RDP, VNC, visual QA).
- **Level 4 — Built-in SSH AI Assistant `ui_action`:** Structured UI action proposals returned by the optional SSH AI Assistant, strictly validated against Enterprise Policy and gated by explicit user confirmation.

---

## 1. Local IPC Transport & Authentication

When **AI Agent Control** is enabled by the user (and allowed by Enterprise Policy), QUASAR Terminal starts an owner-only local IPC server in the runtime control directory:

- **Windows:** Win32 Named Pipe (`\\.\pipe\quasar-agent-<hash>-<pid>-<nonce>`) with an owner-only SDDL DACL (`D:P(A;;GA;;;<user-sid>)`) and `PIPE_REJECT_REMOTE_CLIENTS`.
- **Linux / Unix:** Unix domain socket (`0o600` permissions inside an owner-only `0o700` directory) with `SO_PEERCRED` effective UID verification on every accepted connection.
- **Per-request authentication:** 32-byte random hex token verified in constant time (`ConstantTimeEq`) plus a dual-clock timestamp (`wall_unix_secs` and `mono_ms`, maximum skew ±5 seconds).
- **Live client accounting & revocation:** Active connections are tracked via an atomic RAII connection guard; revoking the token in Settings immediately rotates the token, shuts down the server, and rejects pending calls.
- **Rate limiting:** Configurable token bucket (`1..=60` requests/sec) plus hard cap of 16 concurrent IPC connections and 64 queued requests.

---

## 2. MCP Server (`quasar-terminal mcp`)

Entrypoints:
- `quasar-terminal mcp` — stdio JSON-RPC 2.0 MCP server (supports protocol versions `2025-03-26` and `2024-11-05`).
- `quasar-terminal mcp --ctl-dir <dir>` — bind to a specific control directory.
- `quasar-terminal mcp --guide` — print the quickstart guide to stdout and exit `0` without IPC.

### 2.1 MCP Resources (4)

| URI | MIME Type | IPC Required | Description |
|---|---|---|---|
| `quasar://guide/quickstart` | `text/markdown` | No | Concise AI agent quickstart guide and security rules. |
| `quasar://workspace/snapshot` | `application/json` | Yes | Current workspace state (tabs, active tab, split layout, prompt revisions). |
| `quasar://windows` | `application/json` | Yes | Open application windows and their `WindowSecurityClass`. |
| `quasar://connections` | `application/json` | Yes | Saved connection profiles (host, port, protocol, label — never credentials or keys). |

### 2.2 MCP Tools (23)

| Tool | Required Params | Optional Params | Action Class | Returns |
|---|---|---|---|---|
| `workspace_snapshot` | — | — | `read_only` | Active tab ID, tab list, split layout, slot assignments, prompt revisions. |
| `command_list` | — | — | `read_only` | Policy-filtered commands with locale-independent `stable_id`, localized label, safety class, and shortcut hint. |
| `command_run` | `command_id` | — | `navigate_ui` / `mutate_ui` | Executes a non-sensitive workspace command (`SecuritySensitive` commands are rejected). |
| `tab_open` | — | `cwd`, `ssh_profile` | `mutate_ui` | Opens a local shell tab or connects a saved SSH profile; returns tab info. |
| `tab_focus` | `tab_id` | — | `navigate_ui` | Focuses an existing workspace tab. |
| `tab_close` | `tab_id` | — | `mutate_ui` | Closes an existing workspace tab. |
| `tab_set_split` | `layout`, `slot_tab_ids` | — | `navigate_ui` | Applies split layout (`auto`, `side_by_side`, `stacked`, `one_plus_two`, `two_plus_one`, `grid_2x2`) and assigns tab IDs to slots. |
| `tab_reset_split` | — | — | `navigate_ui` | Resets workspace to single-pane layout. |
| `terminal_read_screen` | `tab_id` | `max_chars` | `terminal_read` | Redacted active screen buffer, `prompt_rev`, and `privacy_held` status. |
| `terminal_list_blocks` | `tab_id` | `limit` | `terminal_read` | Structured OSC 133 command blocks (index, command, exit code, line count). |
| `terminal_read_block` | `tab_id`, `block_index` | `max_chars` | `terminal_read` | Redacted output text and metadata for one OSC 133 command block. |
| `terminal_send_command` | `tab_id`, `command` | `submit` (default `false`) | `terminal_input` | Stages or submits a command through safety guardrails; returns `awaiting_user_confirmation` for `[PROD]` or risky commands. |
| `terminal_wait_prompt` | `tab_id`, `since_prompt_rev` | `timeout_ms` (default `5000`, max `60000`) | `terminal_read` | Waits for `prompt_rev` to advance beyond `since_prompt_rev` or times out cleanly. |
| `connections_list` | — | `query`, `limit` | `read_only` | Filtered saved connection summaries without passwords, tokens, or private keys. |
| `files_list` | `side` (`left`\|`right`) | `limit` | `read_only` | Entries shown in the local (`left`) or remote (`right`) file manager pane. |
| `window_list` | — | — | `read_only` | Open window keys, titles, and `security_class`. |
| `window_focus` | `window_key` | — | `navigate_ui` | Focuses a non-secret, non-protected window. |
| `window_close` | `window_key` | — | `mutate_ui` | Closes a non-modal, non-protected window. |
| `ui_tree` | — | `window_key` | `read_only` | Sanitized UI node tree (`automation_id`, `role`, `label`, `enabled`, `selected`, `focused`, `value`, `rect`, `security_class`); omits `SecretVault`, `AuthChallenge`, and `ForbiddenVault` nodes. |
| `ui_invoke` | `automation_id` | — | `mutate_ui` | Invokes an eligible public UI control by `automation_id`. |
| `ui_set_value` | `automation_id`, `value` | — | `mutate_ui` | Sets text on an eligible public input control (`MaskedSecret` and `ForbiddenVault` blocked). |
| `ui_screenshot` | — | `window_key`, `annotate` (default `false`) | `screenshot` | Base64 PNG with opaque redaction over secret rects and optional Set-of-Mark `[1]..[N]` coordinate table; rejected on `SecretVault` / `AuthChallenge` windows. |
| `ui_wait_idle` | — | `timeout_ms` (default `2000`, max `60000`) | `read_only` | Waits until the UI frame sequence settles after an interaction. |

---

## 3. Direct CLI (`quasar-terminal ctl`)

All 14 `ctl` subcommands authenticate via the owner-only runtime control channel (`ctl.token` + dual-clock stamp):

| Subcommand | Options | Purpose |
|---|---|---|
| `ctl list-tabs` | `[--json]` | List open tabs (ID, title, active status). |
| `ctl new-tab` | `[--cwd <dir>] [--ssh <profile>]` | Open a new local tab or saved SSH profile. |
| `ctl split` | `[horizontal\|vertical\|left\|right\|up\|down] [--direction <dir>] [--cwd <dir>] [--tab <id>]` | Split the workspace pane. |
| `ctl focus` | `<tab> \| --tab <tab>` | Focus a tab by ID or title. |
| `ctl notify` | `<message> \| --message <text> [--tab <id>]` | Post an in-app notification. |
| `ctl paste` | `<tab> <text> \| --tab <id> --text <text>` | Route text paste to a terminal tab (subject to paste guard). |
| `ctl snapshot` | — | Return JSON workspace snapshot (tabs, split layout, prompt revisions). |
| `ctl read-screen` | `<tab> [--max-chars <n>]` | Read redacted terminal screen text. |
| `ctl list-blocks` | `<tab> [--limit <n>]` | List OSC 133 command blocks for a tab. |
| `ctl list-windows` | — | List open windows and their security classes. |
| `ctl run-command` | `<command_id> \| --id <id> \| --command-id <id>` | Execute a non-sensitive workspace command by `stable_id`. |
| `ctl ui-tree` | `[<window>] \| [--window <key>]` | Export sanitized UI automation nodes. |
| `ctl reset-split` | — | Reset split layout to single pane. |
| `ctl set-split` | `--layout <preset> [--tabs <id1,id2,...>] [--tab <id>]` | Apply a multi-pane split layout with explicit slot tabs. |

---

## 4. `automation_id` Taxonomy & Window Security Classes

Every automation node carries a stable, locale-independent `automation_id` prefixed by its `viewport_key`:

- **Window keys:**
  - `root` — main application window.
  - `settings.ai_agent_guide` — **Settings -> AI -> AI Agent Guide** window (`settings.ai_agent_guide.content` exposes the full guide text as a readable label value).
  - `settings.agent_control` — **AI Agent Control** settings window.
  - `ssh.auth_challenge`, `ssh.smartcard_touch`, `sftp.auth_challenge` — authentication challenge scopes (`AuthChallenge`).
  - `vault.*` — Password Vault scopes (`SecretVault`).
  - Modeless tool windows use their registered `automation_key` (or deterministic hash of dialog ID).
- **Control ID format:** `<viewport_key>.<explicit_id | i18n_key | role_ordinal>` (identical across English, Russian, German, Spanish, French, and Simplified Chinese).
- **`WindowSecurityClass`:**
  - `Normal` — inspectable and automatable per user capability toggles.
  - `ProtectedConfirm` — inspectable in `window_list`, but `ui_invoke`, `ui_set_value`, and `window_close` are blocked (`protected_modal_blocked`).
  - `AuthChallenge` — excluded from `ui_tree`, automation, and `ui_screenshot` (`secret_window_blocked`); inline auth rects are also registered as opaque redaction regions on the host viewport.
  - `SecretVault` — strictly excluded from `ui_tree`, automation, and `ui_screenshot` (`secret_window_blocked`).
- **`UiNodeSecurityClass`:** `Public`, `MaskedSecret` (value stripped, rect redacted in screenshots, actions blocked with `secret_control_blocked`), `ForbiddenVault` (omitted from public `ui_tree`, actions blocked).

---

## 5. Built-in SSH AI Assistant `ui_action` Allowlist

When the optional built-in SSH AI Assistant is enabled and consented for a session, it may propose one structured `ui_action` per response (mutually exclusive with shell `command` proposals). Every proposal is re-validated against Enterprise Policy and requires explicit user confirmation before execution:

| `kind` | Parameters | Behavior |
|---|---|---|
| `open_ssh_explorer` | `path` (optional safe remote path) | Focuses the SSH tab, shows SSH Explorer, and follows the requested directory. |
| `open_file_in_editor` | `remote_path` (required safe remote path, no `..` or control chars) | Focuses the SSH tab, navigates to the parent directory, and opens the remote file into the built-in editor (read/open only, never auto-saves). |
| `open_tool` | `tool` (`ping` \| `traceroute` \| `port_forwards` \| `host_tools` \| `files` \| `snippets` \| `network_diagnostics`) | Opens the policy-allowed tool window. |
| `set_split_layout` | `layout` (`auto`, `side_by_side`, `stacked`, `one_plus_two`, `two_plus_one`, `grid_2x2`) | Applies the requested split layout. |
| `reset_split` | — | Resets the active split layout. |
| `focus_tab` | `tab_id` (`> 0`) | Focuses the target workspace tab. |

---

## 6. Enterprise Policy & Security Model

Enterprise Policy (`policy.json` / Windows ADMX GPO / Linux `/etc/quasar-terminal/policy.json`) overrides user settings with fail-closed precedence:

- `allow_agent_control: false` — disables the Agent IPC server, MCP backend, and Settings toggles (`disabled_by_policy`).
- `local_cli_ctl: false` — disables both `ctl` and external agent IPC (`disabled_by_policy`).
- `airgapped` preset — blocks external agent control and AI assistant actions (`disabled_by_policy`).
- `allow_ai_assistant: false` / `allow_sftp: false` / tool-specific flags — restrict Level 4 `ui_action` proposals and `command_list` availability.
- Terminal output is programmatically redacted via `ContextGuard` and `redact_text`; when streamer mode or privacy hold is active, `terminal_read_screen` and `terminal_read_block` withhold sensitive text and signal `privacy_held: true`.
