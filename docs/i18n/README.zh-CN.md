<div align="center">

<img src="../../assets/codebase-256.png" alt="QUASAR Terminal Logo" width="112" height="112" />

# QUASAR Terminal

**基于 Rust 构建的高性能原生远程工作台，集 SSH/SFTP、RDP、VNC、交互式分屏、双栏文件管理、内置 Troy 磁盘审计器、代码编辑、3D 网络诊断与可选 MCP AI 代理控制于一体。**

面向个人与企业永久免费开源 —— 非浏览器运行时、无需账号、无付费墙、无遥测。

[English](../../README.md) | [Deutsch](README.de.md) | [Español](README.es.md) | [Français](README.fr.md) | **简体中文** | [Русский](README.ru.md)

<br />

<img src="../../docs/images/quasar-demo.gif" alt="QUASAR Terminal v6.42 演示" width="900" />

</div>

---

## 界面截图

<p align="center">
  <img src="../../docs/images/01-workspace-map.png" alt="工作空间与动态类星体服务器拓扑图" width="860" /><br />
  <sub><b>工作空间与服务器拓扑图</b> — 按环境分组的已保存连接、分组内快速新建与动态类星体拓扑。</sub>
</p>

<table>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/06-split-layouts.png" alt="交互式多窗格示意分屏布局与 SSH 边框身份标识" /><br /><sub><b>交互式多窗格分屏与 SSH 边框标识</b> — 6 种分屏方案、绿色分屏边框、一键重置与分组/名称/IP 标题。</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/02-ssh-explorer-ai.png" alt="SSH 终端、SFTP 浏览器与可选 AI 助手" /><br /><sub><b>SSH 终端 + SFTP 浏览器 + 可选 AI 助手</b> — 浅绿活动标签高亮、目录同步与命令人工确认。</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/03-file-manager.png" alt="双栏跨协议文件管理器" /><br /><sub><b>双栏跨协议文件管理器</b> — 支持本地、SFTP、SCP、FTP/FTPS、SMB、NFS 与 S3 原生拖拽。</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/04-code-editor.png" alt="内置代码编辑器、语法高亮、Markdown/JSON/Diff 与正则查找替换" /><br /><sub><b>代码编辑器与正则查找/替换</b> — 语法高亮、Markdown 预览、JSON 树、Diff 对比及远程 <code>sudo</code>/<code>doas</code> 保存。</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/07-network-topology-3d.png" alt="统一原生 3D 网络拓扑与主机详情面板" /><br /><sub><b>原生 3D 网络拓扑</b> — 多子网 3D 拓扑图、开放端口风险着色、主机检查器与 XLSX 导出。</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/05-network-ping.png" alt="多主机 Ping 监控与实时 RTT 图表" /><br /><sub><b>多主机 Ping 监控与 RTT 图表</b> — 并发延迟监测、丢包统计与 CSV 导出。</sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/09-troy-disk-auditor.png" alt="内置 Troy 磁盘审计器旭日图与收集器" /><br /><sub><b>内置 Troy 磁盘审计器</b> — 支持本地、SMB、SSH、SFTP、FTP/FTPS 与 S3 的交互式旭日图、所有者筛选与跨协议 ZIP64 备份。</sub></td>
    <td align="center" width="50%"><img src="../../docs/images/10-troy-ssh-scanning.png" alt="内置 Troy 磁盘审计器实时远程 SSH 扫描" /><br /><sub><b>Troy 磁盘审计器 — 实时远程扫描</b> — 高速流式 SSH/SFTP/FTP/S3 扫描，实时显示速率并支持随时停止并查看。</sub></td>
  </tr>
</table>

<p align="center">
  <img src="../../docs/images/08-ai-agent-control.png" alt="可选外部 AI 代理界面控制（MCP、CLI 与 AccessKit）" width="860" /><br />
  <sub><b>外部 AI 代理界面控制（Opt-in）</b> — 默认关闭、只读起步、敏感信息遮蔽与实时审计日志。</sub>
</p>

---

## 为什么选择 QUASAR Terminal？

- **原生 Rust 性能：** 瞬间启动、事件驱动的界面唤醒机制，空闲状态下 CPU/GPU 占用接近于零。
- **一站式远程工作空间：** 集成 SSH/SFTP/SCP、RDP（IronRDP）、VNC、FTP/FTPS、SMB/NFS、S3、本地终端、串口、隧道、代码片段、宏录制与网络工具。
- **个人与企业 100% 免费：** 采用 Apache-2.0 协议，无会话数量限制，无云账号绑定，无任何遥测数据采集。
- **默认安全设计：** 加密密码库集成系统级保护（Windows DPAPI / Credential Manager、Linux Secret Service），支持企业策略（Windows ADMX/GPO 与 Linux JSON）、主播模式遮蔽，且所有 AI 与代理控制功能默认完全关闭。

## 核心功能

- **SSH + SSH Explorer + 分屏 + 遥测：** 低延迟高吞吐终端与侧边文件树共享单条 SSH 连接；统一自动重连引擎（含系统级 TCP keepalive 与 `.bak` 配置自动备份）；独立 **进程与遥测** 窗口（CPU、RAM/SWAP、磁盘读写、网络/隧道收发 2×4 Braille 图表、可排序进程表与 `SIGTERM`/`SIGKILL` 确认）；左侧栏磁贴式 **工具** 启动器与活跃工具任务栏；交互式分屏分组深绿边框与一键取消分屏、浅绿活动标签高亮与 SSH 右上边框身份标识；双向权限编辑弹窗（八进制 ↔ 复选框 ↔ 符号）；PC/SC 原生 PIV 智能卡认证；自适应 VPN 旁路路由；`Shift`（密码）/ `Alt`（历史）快捷菜单；Smart Paste Guard；`PROD`/`STG`/`LAB` 环境隔离；正则输出高亮与规则编辑器；`OSC 8`/`OSC 133`、`ZMODEM`、`ssh-copy-id`、`Run on N Hosts`、会话日志 TXT/HTML 导出、WinRM 重连、分离窗口、`Ctrl+K` 命令面板及 OpenSSH SFTP。
- **内置 Troy 磁盘审计器（`v0.12.0`）：** 支持本地、SMB/UNC、SSH、SFTP、FTP/FTPS 与 S3 的交互式旭日图与 8 类文件图例卡片，完整支持 Linux Btrfs 子卷扫描（本地与远程 SSH）、子目录重新扫描（`F5`）、延迟所有者索引、零临时盘流式 ZIP64 备份及跨协议复制/移动/远程重试删除。
- **RDP 与 VNC（Windows 与 Linux 全功能对等）：** RDP 实时连接日志终端、TLS 1.2 兼容回退、自动重连、真实连接测试与 Ping 可达性标记、多显示器、驱动器与 USB 重定向、Entra ID、触控与相对鼠标、音频、智能卡认证、RD 网关、`.rdp` 导入导出及 VNC（RFB）2K/4K Tight 增量渲染、非阻塞重连浮层、剪贴板同步与全屏。
- **双栏文件管理器：** 左右面板独立连接本地磁盘、SSH/SFTP、SCP、自愈式 FTP/FTPS（`REST`/`MDTM` 断点续传与明文 FTP 回退）、SMB、NFS 或自愈式虚拟化 S3（`Range`/`If-Match` 续传与原地 STS 令牌刷新），提供可排序“类型”列、批量拖拽合并单任务卡片及绿色“完成。关闭”按钮、服务器间直传、递归搜索、压缩包处理以及 Windows / GNOME Wayland / X11 原生拖拽。
- **内置代码编辑器与错误日志：** `syntect`/`two-face` 语法高亮、**Markdown 预览**、**JSON 树视图**、**Diff 对比**、大日志查看器、正则浮动查找替换、JSON/XML 格式化、多阶段远程 `sudo`/`doas` 保存与 `0600 root` 读取，以及支持搜索与表头排序的错误日志表格（详情区支持持久化缩放与划选复制）。
- **3D 网络拓扑、路由追踪与本地服务：** Windows 与 Linux 统一原生 3D 网络拓扑（防 VPN/透明代理拦截、按开放端口风险绿/橙/红着色、显示主机名+IP、右侧主机检查器与 XLSX 导出）、5pt 红色地图路由追踪（Linux 原生 OpenStreetMap 视图）、多主机 Ping 监控与 RTT 图表/CSV 导出、端口扫描、网络唤醒、IPv6 及内置 SFTP/HTTP/TFTP/VNC/NFS 服务。
- **原生安装程序、AI 代理控制、密码库、企业策略与 6 种语言：** 提供带实时动态类星体侧边栏的 Windows 原生安装程序 `setup.exe` 与内置更新（Windows 安装程序/ZIP、Fedora RPM、`.deb`、AppImage），配备网页风格更新日志与完整 `UPDATE` 协议记录；在 **设置 → AI** 统一集成内置 SSH AI 助手（64 KiB 完整回复、经用户确认的 `ui_action` 与远程文件直接打开编辑、安全重试、可编辑任务目标）以及四级可选外部 AI 代理控制；集成“确认与记住的决定”中心、密码库自动备份与命名凭据、`known_hosts` 管理器、只读企业策略（ADMX/GPO 与 Linux JSON）、多格式会话导入与 `ssh_config`、`LowPower`/`Software`（Direct3D 12 WARP）/`HighPerformance` 图形模式及零空闲重绘极简界面；支持 6 种界面语言与 75%–175% DPI 缩放。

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
- **Windows x64（原生安装程序 — 推荐）：** 前往 [GitHub Releases](https://github.com/qzartec/quasar/releases) 下载并运行 `QUASAR-<版本>-win64-setup.exe`，提供带实时动态类星体侧边栏的引导式安装、开始菜单/桌面快捷方式、Windows 已安装应用注册（`uninstall.exe` 保留用户配置与密码库）、SHA-256 校验与无缝应用内自动更新（支持 `--silent`）。
- **Windows x64（便携版 ZIP）：** 前往 [GitHub Releases](https://github.com/qzartec/quasar/releases) 下载 `QUASAR-<版本>-win64.zip`，解压后运行 `QUASAR.exe`。
- **Fedora Linux x86_64（[COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — 推荐，Fedora 43–45 支持 `dnf` 自动更新）：**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64（直接安装 RPM）：**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.45.0-1.fc45/quasar-terminal-6.45.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64（`.deb` 安装包）：**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.45.0-1.fc45/quasar-terminal_6.45.0_amd64.deb
  sudo apt install ./quasar-terminal_6.45.0_amd64.deb
  ```
- **Linux x86_64（通用 AppImage — Ubuntu、Debian、Mint、Arch、Fedora）：**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.45.0-1.fc45/QUASAR-Terminal-6.45.0-x86_64.AppImage
  chmod +x QUASAR-Terminal-6.45.0-x86_64.AppImage
  ./QUASAR-Terminal-6.45.0-x86_64.AppImage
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
