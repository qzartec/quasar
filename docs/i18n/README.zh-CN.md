<div align="center">

<img src="../../assets/codebase-256.png" alt="QUASAR Terminal Logo" width="112" height="112" />

# QUASAR Terminal

**基于 Rust 构建的高性能原生远程工作台，集 SSH/SFTP、RDP、VNC、双栏文件管理、代码编辑与网络诊断于一体。**

面向个人与企业永久免费开源 —— 非浏览器运行时、无需账号、无付费墙、无遥测。

[English](../../README.md) | [Deutsch](README.de.md) | [Español](README.es.md) | [Français](README.fr.md) | **简体中文** | [Русский](README.ru.md)

<br />

<img src="../../docs/images/quasar-demo.gif" alt="QUASAR Terminal 演示" width="900" />

</div>

---

## 界面截图

<p align="center">
  <img src="../../docs/images/01-workspace-map.png" alt="工作空间与服务器拓扑图" width="860" /><br />
  <sub><b>工作空间与服务器拓扑图</b> — 按环境分组的已保存连接与交互式拓扑。</sub>
</p>

<table>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/02-ssh-explorer-ai.png" alt="SSH 终端、SFTP 浏览器与可选 AI 助手" /><br /><sub><b>SSH 终端 + SFTP 浏览器 + 可选 AI 助手</b></sub></td>
    <td align="center" width="50%"><img src="../../docs/images/03-file-manager.png" alt="双栏跨协议文件管理器" /><br /><sub><b>双栏跨协议文件管理器</b></sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/04-code-editor.png" alt="内置代码编辑器与查找替换" /><br /><sub><b>代码编辑器与查找/替换</b></sub></td>
    <td align="center" width="50%"><img src="../../docs/images/05-network-ping.png" alt="多主机 Ping 监控与 RTT 图表" /><br /><sub><b>多主机 Ping 监控与 RTT 图表</b></sub></td>
  </tr>
</table>

---

## 为什么选择 QUASAR Terminal？

- **原生 Rust 性能：** 瞬间启动、事件驱动的界面唤醒机制，空闲状态下 CPU/GPU 占用接近于零。
- **一站式远程工作空间：** 集成 SSH/SFTP/SCP、RDP（IronRDP）、VNC、FTP/FTPS、SMB/NFS、S3、本地终端、串口、隧道、宏录制与网络工具。
- **个人与企业 100% 免费：** 采用 Apache-2.0 协议，无会话数量限制，无云账号绑定，无任何遥测数据采集。
- **默认安全设计：** 加密密码库集成系统级保护（Windows DPAPI / Credential Manager、Linux Secret Service）；内置 AI 助手默认完全关闭，仅在用户针对具体 SSH 会话明确授权后启用，并支持敏感信息掩码与命令执行确认。

## 核心功能

- **SSH + SSH Explorer：** 低延迟高吞吐终端与侧边文件树共享单条 SSH 连接，交互式示意分屏布局（长按标签页或右键菜单提供 6 种布局、支持拖拽放入分屏区域、当前活动标签浅绿背景高亮、活跃分屏绿色边框及固定标签布局持久化），终端窗口右上边框直接展示 SSH 连接身份（分组、名称与 IP，支持主播模式遮蔽），加固 SSH `Ctrl+C` 与方向键输入可靠性（自动升级 `bash`、提示符重置 `DECCKM`、控制台事件防护），基于 PC/SC 的原生 PIV 智能卡 SSH 认证（支持槽位选择、独立 PIN 与触摸确认），支持优先使用系统 SSH 代理配置项及自动代理回退，长按 `1 秒` 或快速双击 `Shift`（密码，`Shift+1..9`）与 `Alt`（命令历史，`Alt+1..9`）即可呼出快捷子菜单，光标与密码/密码库输入框边框按键盘布局变色（英文绿色、其他语言橙色），分组标题内联 `+` 按钮快速新建连接，支持真实 SSH 连接测试与自动提示保存密码至密码库，紧凑状态栏内置全局 SSH 监控开关，支持 Smart Paste Guard、`PROD`/`STG`/`LAB` 环境隔离、正则输出高亮、`OSC 8`/`OSC 133`、内置 `ZMODEM`、`ssh-copy-id`、分阶段 `Run on N Hosts`、自动日志与 HTML/TXT 导出、独立分离窗口（`Tear-off`）、`Ctrl+K` 命令面板、完整 OpenSSH SFTP（`ssh -s sftp`）及 Windows / GNOME Wayland / X11 原生拖拽。
- **RDP 与 VNC（Windows 与 Linux 全功能对等）：** RDP 实时连接日志终端（连接失败时可直接选中复制），TLS 1.2 兼容回退、真实连接测试与 RDP 卡片 Ping 可达性标记，故障诊断与确认无 NLA 重试，多显示器、剪贴板控制、驱动器与 USB 重定向、Entra ID、触控与相对鼠标、音频、智能卡认证、RD 网关、`.rdp` 导入导出及 VNC（RFB）剪贴板同步与全屏。
- **双栏文件管理器：** 左右面板独立连接本地磁盘、SSH/SFTP、FTP/FTPS、SMB、NFS 或 S3，支持服务器间直传、双层进度条、递归搜索以及 Windows / GNOME Wayland / X11 原生拖拽。
- **内置代码编辑器与错误日志：** `syntect`/`two-face` 语法高亮、正则浮动查找替换、JSON/XML 格式化、多阶段远程 `sudo`/`doas` 保存与 `0600 root` 读取，以及支持搜索与表头排序的错误日志表格（详情区支持持久化缩放与划选自动复制气泡提示）。
- **网络拓扑、路由追踪与本地服务：** Windows 与 Linux 统一原生 3D 网络拓扑（防 VPN/透明代理拦截、按开放端口风险橙/红着色并显示主机名+IP）、5pt 红色地图路由追踪（Linux 原生 OpenStreetMap 视图）、多主机 Ping 监控与 RTT 图表/CSV 导出、端口扫描、网络唤醒、IPv6 及内置 SFTP/HTTP/TFTP/VNC/NFS 服务。
- **原生安装程序、AI 代理控制、密码库、企业策略与 6 种语言：** 提供带动态类星体侧边栏的 Windows 原生安装程序 `setup.exe` 与内置更新（Windows 安装程序/ZIP、Fedora RPM、`.deb`、AppImage），配备网页风格更新日志与完整 `UPDATE` 协议记录；在 **设置 → AI** 统一集成内置 SSH AI 助手（64 KiB 完整回复、经用户确认的 `ui_action` 与远程文件直接打开编辑、安全重试、可编辑任务目标）以及四级可选外部 AI 代理控制；集成“确认与记住的决定”中心、命名密码库凭据、`known_hosts` 管理器、只读企业策略模式、多格式会话导入与 `ssh_config`、`LowPower`/`Software`（Direct3D 12 WARP）/`HighPerformance` 图形模式及零空闲重绘极简界面；支持 English、Deutsch、Español、Français、简体中文、Русский 与 75%–175% DPI 缩放。

## AI 代理界面控制与自动化文档（默认关闭）

QUASAR Terminal 在 **设置 → AI** 中提供默认关闭（fail-closed）的四级外部 AI 代理控制：stdio MCP 服务器（`quasar-terminal mcp`，23 个工具与 4 个资源）、CLI（`quasar-terminal ctl`，14 个子命令）、基于 AccessKit 的原生无障碍树（Windows UIA / Linux AT-SPI2）以及自动遮蔽敏感字段的 Set-of-Mark 截图：
- [llms.txt](../../llms.txt) — 面向 AI 代理的精简机器可读索引。
- [AI-AGENT-GUIDE.md](../../AI-AGENT-GUIDE.md) — 快速上手手册、MCP 配置示例、最佳调用顺序与错误恢复表。
- [docs/AI-AGENT-CONTROL.md](../../docs/AI-AGENT-CONTROL.md) — 完整技术参考（23 个 MCP 工具、4 个资源、14 条 `ctl` 命令、`automation_id`、`ui_action` 与企业策略）。

## 安装方式

- **Windows x64 (Scoop)：**
  ```powershell
  scoop bucket add qzartec https://github.com/qzartec/scoop-bucket
  scoop install qzartec/quasar-terminal
  ```
- **Windows x64 (`winget` — 自动检查与 CLA 已通过 [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs/pulls?q=is%3Apr+Qzartec.QuasarTerminal)，等待合并)：**
  ```powershell
  winget install Qzartec.QuasarTerminal
  ```
- **Windows x64 (`Chocolatey` — 自动验证已通过 [community.chocolatey.org](https://community.chocolatey.org/packages/quasar-terminal)，等待人工审核)：**
  ```powershell
  choco install quasar-terminal
  ```
- **Windows x64（原生安装程序 — 推荐）：** 前往 [GitHub Releases](https://github.com/qzartec/quasar/releases) 下载并运行 `QUASAR-<版本>-win64-setup.exe`，提供引导式安装、开始菜单/桌面快捷方式、Windows 已安装应用注册（`uninstall.exe` 保留用户配置与密码库）、SHA-256 校验与无缝应用内自动更新（支持 `--silent`）。
- **Windows x64（便携版 ZIP）：** 前往 [GitHub Releases](https://github.com/qzartec/quasar/releases) 下载 `QUASAR-<版本>-win64.zip`，解压后运行 `QUASAR.exe`。
- **Fedora Linux x86_64（[COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — 推荐，Fedora 43–45 支持 `dnf` 自动更新）：**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64（直接安装 RPM）：**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal-6.42.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64（`.deb` 安装包）：**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal_6.42.0_amd64.deb
  sudo apt install ./quasar-terminal_6.42.0_amd64.deb
  ```
- **Linux x86_64（通用 AppImage — Ubuntu、Debian、Mint、Arch、Fedora）：**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/QUASAR-Terminal-6.42.0-x86_64.AppImage
  chmod +x QUASAR-Terminal-6.42.0-x86_64.AppImage
  ./QUASAR-Terminal-6.42.0-x86_64.AppImage
  ```
- **Linux x86_64（Homebrew）：**
  ```bash
  brew tap qzartec/tap && brew install quasar-terminal
  ```
- **Nix / NixOS（Flake）：**
  ```bash
  nix run github:qzartec/quasar
  ```
- **Linux（Flatpak / Flathub — 清单已就绪，待审核）：** `io.github.qzartec.QuasarTerminal`（[qzartec/flathub](https://github.com/qzartec/flathub/tree/io.github.qzartec.QuasarTerminal)）。

从源码编译：

```bash
git clone https://github.com/qzartec/quasar.git
cd quasar
cargo build --release --locked
```

## 许可证与署名要求

本项目基于 **Apache License 2.0** 开源 —— 详见 [LICENSE](../../LICENSE) 与 [NOTICE](../../NOTICE)。  
根据 Apache-2.0 第 4(d) 条规定，任何二次分发或 Fork 均须保留 [NOTICE](../../NOTICE) 中的原作者署名声明。

Copyright © 2026 Andrey Filatov, Egor Filatov.
