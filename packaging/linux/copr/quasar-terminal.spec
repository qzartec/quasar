Name:           quasar-terminal
Version:        6.45.0
Release:        1%{?dist}
Summary:        QUASAR Terminal - native Rust remote access workspace

License:        Apache-2.0
URL:            https://github.com/qzartec/quasar
Source0:        https://github.com/qzartec/quasar/archive/refs/heads/main.tar.gz#/%{name}-%{version}.tar.gz

Provides:       codebase-terminal = %{version}-%{release}
Obsoletes:      codebase-terminal < 6.28.0

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc
BuildRequires:  gcc-c++
BuildRequires:  cmake
BuildRequires:  desktop-file-utils
BuildRequires:  libappstream-glib
BuildRequires:  make
BuildRequires:  perl
BuildRequires:  pkgconf-pkg-config
BuildRequires:  openssl-devel
BuildRequires:  gtk3-devel
BuildRequires:  webkit2gtk4.1-devel
BuildRequires:  libxcb-devel
BuildRequires:  wayland-devel
BuildRequires:  libxkbcommon-devel
BuildRequires:  pkgconfig(alsa)
BuildRequires:  pkgconfig(dbus-1)

Requires:       openssh-clients
Requires:       iputils
Requires:       xauth
Requires:       xorg-x11-server-Xephyr
Requires:       libcanberra-gtk3
Requires:       libsecret
Requires:       gtk3
Requires:       webkit2gtk4.1

%description
QUASAR Terminal combines SSH/SFTP, RDP, VNC, interactive split layouts,
dual-pane file management, code editing, tunnels, network utilities, and
opt-in four-level AI agent control (MCP/CLI/AT-SPI2) in a single native
Rust workspace.

%prep
%autosetup -n quasar-main

%build
export OPENSSL_NO_VENDOR=1
export QUASAR_RPM_RELEASE="%{release}"
cargo build --release -p quasar-terminal --locked

%install
install -Dm0755 target/release/quasar-terminal %{buildroot}%{_bindir}/quasar-terminal
install -Dm0644 packaging/linux/quasar-terminal.desktop %{buildroot}%{_datadir}/applications/quasar-terminal.desktop
install -Dm0644 packaging/linux/io.github.qzartec.QuasarTerminal.metainfo.xml %{buildroot}%{_metainfodir}/io.github.qzartec.QuasarTerminal.metainfo.xml
install -Dm0644 assets/codebase-256.png %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/codebase.png
install -Dm0644 README.md %{buildroot}%{_docdir}/%{name}/README.md
install -Dm0644 packaging/RELEASE-NOTES.md %{buildroot}%{_docdir}/%{name}/RELEASE-NOTES.md
install -Dm0644 AI-AGENT-GUIDE.md %{buildroot}%{_docdir}/%{name}/AI-AGENT-GUIDE.md
install -Dm0644 llms.txt %{buildroot}%{_docdir}/%{name}/llms.txt
install -Dm0644 LICENSE %{buildroot}%{_licensedir}/%{name}/LICENSE
install -Dm0644 LICENSE.txt %{buildroot}%{_licensedir}/%{name}/LICENSE.txt
install -Dm0644 NOTICE %{buildroot}%{_licensedir}/%{name}/NOTICE
install -Dm0644 assets/NOTICE-ASSETS.txt %{buildroot}%{_licensedir}/%{name}/NOTICE-ASSETS.txt
install -Dm0644 assets/NOTICE-Natural-Earth.txt %{buildroot}%{_licensedir}/%{name}/NOTICE-Natural-Earth.txt
cp -a assets/licenses %{buildroot}%{_licensedir}/%{name}/assets
cp -a assets/license-sources %{buildroot}%{_docdir}/%{name}/asset-sources
desktop-file-validate %{buildroot}%{_datadir}/applications/quasar-terminal.desktop
appstream-util validate-relax --nonet %{buildroot}%{_metainfodir}/io.github.qzartec.QuasarTerminal.metainfo.xml

%post
update-desktop-database &>/dev/null || :
gtk-update-icon-cache -q %{_datadir}/icons/hicolor &>/dev/null || :

%postun
update-desktop-database &>/dev/null || :
gtk-update-icon-cache -q %{_datadir}/icons/hicolor &>/dev/null || :

%files
%{_bindir}/quasar-terminal
%{_datadir}/applications/quasar-terminal.desktop
%{_metainfodir}/io.github.qzartec.QuasarTerminal.metainfo.xml
%{_datadir}/icons/hicolor/256x256/apps/codebase.png
%doc %{_docdir}/%{name}/
%license %{_licensedir}/%{name}/

%changelog
* Wed Dec 30 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.45.0-1
- Release QUASAR Terminal 6.45.0 for Fedora COPR (Apache-2.0).

* Tue Dec 29 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.44.0-1
- Release QUASAR Terminal 6.44.0 for Fedora COPR (Apache-2.0).

* Thu Dec 24 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.43.0-1
- Release QUASAR Terminal 6.43.0 for Fedora COPR (Apache-2.0).

* Tue Dec 22 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.42.0-1
- Release QUASAR Terminal 6.42.0 for Fedora COPR (Apache-2.0).

* Sun Dec 20 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.41.0-1
- Release QUASAR Terminal 6.41.0 for Fedora COPR (Apache-2.0).

* Fri Dec 18 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.40.0-1
- Release QUASAR Terminal 6.40.0 for Fedora COPR (Apache-2.0).

* Wed Dec 16 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.39.0-1
- Release QUASAR Terminal 6.39.0 for Fedora COPR (Apache-2.0).

* Sun Dec 13 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.37.0-1
- Release QUASAR Terminal 6.37.0 for Fedora COPR (Apache-2.0).

* Fri Dec 11 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.36.0-1
- Release QUASAR Terminal 6.36.0 for Fedora COPR (Apache-2.0).

* Fri Dec 11 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.35.0-1
- Release QUASAR Terminal 6.35.0 for Fedora COPR (Apache-2.0).

* Wed Dec 09 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.34.0-1
- Release QUASAR Terminal 6.34.0 for Fedora COPR (Apache-2.0).

* Sun Dec 06 2026 Andrey Filatov <druid123@users.noreply.github.com> - 6.29.0-1
- Release QUASAR Terminal 6.29.0 for Fedora COPR (Apache-2.0).
