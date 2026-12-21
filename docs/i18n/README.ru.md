<div align="center">

<img src="../../assets/codebase-256.png" alt="QUASAR Terminal Logo" width="112" height="112" />

# QUASAR Terminal

**Быстрое нативное рабочее пространство на Rust для SSH/SFTP, RDP, VNC, управления файлами, редактирования кода и сетевой диагностики.**

Бесплатно и с открытым исходным кодом для физических лиц и корпораций — без браузерного движка, без аккаунтов, без подписок и без телеметрии.

[English](../../README.md) | [Deutsch](README.de.md) | [Español](README.es.md) | [Français](README.fr.md) | [简体中文](README.zh-CN.md) | **Русский**

<br />

<img src="../../docs/images/quasar-demo.gif" alt="Демонстрация QUASAR Terminal" width="900" />

</div>

---

## Скриншоты

<p align="center">
  <img src="../../docs/images/01-workspace-map.png" alt="Рабочее пространство и карта серверов" width="860" /><br />
  <sub><b>Рабочее пространство и карта серверов</b> — сохранённые подключения по группам и интерактивная топология.</sub>
</p>

<table>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/02-ssh-explorer-ai.png" alt="SSH-терминал, SFTP Explorer и ИИ-помощник" /><br /><sub><b>SSH-терминал + SFTP Explorer + ИИ-помощник</b></sub></td>
    <td align="center" width="50%"><img src="../../docs/images/03-file-manager.png" alt="Двухпанельный файловый менеджер" /><br /><sub><b>Двухпанельный файловый менеджер</b></sub></td>
  </tr>
  <tr>
    <td align="center" width="50%"><img src="../../docs/images/04-code-editor.png" alt="Редактор кода с поиском и заменой" /><br /><sub><b>Редактор кода и Поиск/Замена</b></sub></td>
    <td align="center" width="50%"><img src="../../docs/images/05-network-ping.png" alt="Многохостовый Ping-монитор с графиком RTT" /><br /><sub><b>Ping-монитор и графики RTT</b></sub></td>
  </tr>
</table>

---

## Почему QUASAR Terminal?

- **Нативная производительность Rust:** мгновенный запуск, событийное пробуждение интерфейса и почти нулевая нагрузка на CPU/GPU в простое.
- **Всё в одном окне:** SSH/SFTP/SCP, RDP (IronRDP), VNC, FTP/FTPS, SMB/NFS, S3, локальные терминалы, COM/Serial, туннели, макросы и сетевые утилиты.
- **100% бесплатно для физлиц и организаций:** лицензия Apache-2.0, без лимита на количество сессий, без обязательного облака и телеметрии.
- **Безопасность по умолчанию:** шифрованное хранилище паролей с системной защитой (Windows DPAPI / Credential Manager, Linux Secret Service). Встроенный ИИ-помощник полностью выключен по умолчанию, требует явного согласия на конкретную SSH-сессию, маскирует секреты и запрашивает подтверждение команд.

## Основные возможности

- **SSH + SSH Explorer:** высокоотзывчивый терминал и дерево файлов поверх одной SSH-сессии, интерактивные схематические сплит-раскладки (6 схем по удержанию вкладки или через контекстное меню, перетаскивание вкладок в секторы, слабо-зелёная подсветка активной вкладки, рамка активного сплита и сохранение раскладки закреплённых вкладок), заголовок SSH-подключения (группа, имя, IP с маскированием в Streamer Mode) на правой верхней рамке терминала, устойчивая работа `Ctrl+C` и стрелок в SSH (`bash`-апгрейд, сброс `DECCKM`, защита консольных событий), нативный вход по смарт-карте PIV через PC/SC (выбор слота, изолированный PIN и подтверждение касанием), приоритет системного SSH-агента в профиле и автоматический откат агента, быстрые подменю по удержанию `1 с` или быстрому двойному нажатию `Shift` (Пароли, `Shift+1..9`) и `Alt` (История команд, `Alt+1..9`), цветовой индикатор раскладки на курсоре и полях паролей/Vault (зелёный — английский, оранжевый — другие раскладки), быстрое создание подключений прямо в группе кнопкой `+`, реальная проверка подключения SSH и предложение сохранить пароль в Vault, глобальный переключатель мониторинга SSH в компактной нижней панели, Smart Paste Guard, метки окружений `PROD`/`STG`/`LAB`, подсветка вывода с редактором правил, ссылки `OSC 8` и `OSC 133`, встроенный `ZMODEM`, `ssh-copy-id`, пакетное выполнение `Run on N Hosts`, автологирование и экспорт HTML/TXT, открепление вкладок (`Tear-off`), палитра команд `Ctrl+K`, полноценный OpenSSH SFTP (`ssh -s sftp`), карточки конфликтов и Drag & Drop (Windows, GNOME/Wayland, X11).
- **RDP и VNC (Windows и Linux):** живой терминал журнала подключения RDP (с выделением и копированием при ошибке), совместимость с TLS 1.2 при сбросе TLS 1.3, реальная проверка подключения и маркеры доступности (ping) на карточках RDP, диагностика ошибок и подтверждаемый повтор без NLA, несколько мониторов, управление буфером обмена, проброс дисков и USB, Entra ID, Touch и Relative Mouse, звук, смарт-карты, RD Gateway, импорт/экспорт `.rdp` и VNC (RFB) с синхронизацией буфера и полноэкранным режимом.
- **Двухпанельный файловый менеджер:** независимые endpoints (локальный диск, SSH/SFTP, FTP/FTPS, SMB, NFS, S3), межсерверное копирование, двухслойный индикатор прогресса, рекурсивный поиск и нативный Drag & Drop на Windows, GNOME/Wayland и X11.
- **Встроенный редактор кода и логи ошибок:** подсветка синтаксиса (`syntect`/`two-face`), плавающий «Поиск и замена» с регулярными выражениями, форматирование JSON/XML, многоступенчатое сохранение удалённых файлов через `sudo`/`doas` и чтение `0600 root`, а также сортируемая таблица логов ошибок с поиском, зумом деталировки и копированием выделения.
- **Сетевая топология, трассировка и серверы:** единая нативная 3D-топология на Windows и Linux с защитой от VPN-перехвата, цветовой индикацией открытых портов (оранжевый/красный) и подписями Имя + IP, трассировка на карте (нативный OpenStreetMap на Linux и WebView2 на Windows) с красной линией 5 pt, Ping-монитор с графиками RTT и CSV, сканер портов, Wake-on-LAN, IPv6 и локальные серверы SFTP/HTTP/TFTP/VNC/NFS.
- **Удобные обновления, ИИ-управление, Vault, политики и 6 языков интерфейса:** нативный Windows-инсталлятор `setup.exe` с анимированной боковой панелью и встроенные автообновления (Windows installer/ZIP, Fedora RPM, `.deb`, AppImage) с веб-окном «Что нового» и протоколом `UPDATE`; единое подменю **Настройки → ИИ** со встроенным ИИ-помощником (ответы до 64 КиБ, подтверждаемые `ui_action` с прямым открытием удалённого файла в редакторе, безопасный повтор вопросов, редактируемая «Цель задачи») и 4-уровневым opt-in управлением внешними ИИ-агентами; центр «Подтверждения и запомненные решения», именованные учётные данные Vault, менеджер `known_hosts`, корпоративный режим политик (read-only), импортёры сессий и `ssh_config`, режимы графики `LowPower`/`Software` (Direct3D 12 WARP)/`HighPerformance`, минималистичный режим (`0` холостых перерисовок), English, Deutsch, Español, Français, 简体中文, Русский (масштабирование DPI 75–175%).

## Управление интерфейсом ИИ-агентами (Opt-in)

QUASAR Terminal поддерживает 4-уровневое управление внешними ИИ-агентами (выключено по умолчанию, fail-closed, режим только чтения при старте): stdio MCP-сервер (`quasar-terminal mcp`, 23 инструмента и 4 ресурса), CLI (`quasar-terminal ctl`, 14 подкоманд), нативное дерево доступности AccessKit (Windows UIA / Linux AT-SPI2) и защищённые скриншоты Set-of-Mark с закрашиванием секретов. Все настройки и встроенная инструкция собраны в **Настройки → ИИ**:
- [llms.txt](../../llms.txt) — краткий машиночитаемый индекс для ИИ-агентов.
- [AI-AGENT-GUIDE.md](../../AI-AGENT-GUIDE.md) — краткое руководство, конфигурация MCP, оптимальный порядок вызовов и обработка ошибок.
- [docs/AI-AGENT-CONTROL.md](../../docs/AI-AGENT-CONTROL.md) — полный технический справочник (23 MCP-инструмента, 4 ресурса, 14 команд `ctl`, `automation_id`, `ui_action` и политики).

## Установка

- **Windows x64 (Scoop):**
  ```powershell
  scoop bucket add qzartec https://github.com/qzartec/scoop-bucket
  scoop install qzartec/quasar-terminal
  ```
- **Windows x64 (`winget` — проверки и CLA пройдены в [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs/pulls?q=is%3Apr+Qzartec.QuasarTerminal), ожидает мержа):**
  ```powershell
  winget install Qzartec.QuasarTerminal
  ```
- **Windows x64 (`Chocolatey` — автопроверки пройдены на [community.chocolatey.org](https://community.chocolatey.org/packages/quasar-terminal), ожидает модератора):**
  ```powershell
  choco install quasar-terminal
  ```
- **Windows x64 (нативный установщик — рекомендуется):** скачайте и запустите `QUASAR-<версия>-win64-setup.exe` на [GitHub Releases](https://github.com/qzartec/quasar/releases) — установка с ярлыками «Пуск»/Рабочий стол, регистрацией в «Приложения и возможности» (`uninstall.exe` сохраняет профиль и Vault), проверкой SHA-256 и бесшовными автообновлениями (поддерживается `--silent`).
- **Windows x64 (Portable ZIP):** скачайте `QUASAR-<версия>-win64.zip` на [GitHub Releases](https://github.com/qzartec/quasar/releases), распакуйте и запустите `QUASAR.exe`.
- **Fedora Linux x86_64 ([COPR](https://copr.fedorainfracloud.org/coprs/qzartec/quasar-terminal/) — рекомендуется, Fedora 43–45, автообновления `dnf`):**
  ```bash
  sudo dnf copr enable qzartec/quasar-terminal
  sudo dnf install quasar-terminal
  ```
- **Fedora Linux x86_64 (прямой RPM):**
  ```bash
  sudo dnf5 install -y https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal-6.42.0-1.fc45.x86_64.rpm
  ```
- **Debian / Ubuntu x86_64 (пакет `.deb`):**
  ```bash
  curl -LO https://github.com/qzartec/quasar/releases/download/v6.42.0-1.fc45/quasar-terminal_6.42.0_amd64.deb
  sudo apt install ./quasar-terminal_6.42.0_amd64.deb
  ```
- **Linux x86_64 (универсальный AppImage — Ubuntu, Debian, Mint, Arch, Fedora):**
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
- **Linux (Flatpak / Flathub — манифест готов, ожидает публикации):** `io.github.qzartec.QuasarTerminal` ([qzartec/flathub](https://github.com/qzartec/flathub/tree/io.github.qzartec.QuasarTerminal)).

Сборка из исходного кода:

```bash
git clone https://github.com/qzartec/quasar.git
cd quasar
cargo build --release --locked
```

## Лицензия и атрибуция

Распространяется под лицензией **Apache License 2.0** — см. [LICENSE](../../LICENSE) и [NOTICE](../../NOTICE).  
В соответствии с разделом 4(d) Apache-2.0 любой форк или производная сборка обязаны сохранять уведомление об авторстве из файла [NOTICE](../../NOTICE).

Copyright © 2026 Andrey Filatov, Egor Filatov.
