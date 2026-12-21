Name:           quasar-terminal
Version:        %{quasar_version}
Release:        %{?quasar_rpm_release}%{!?quasar_rpm_release:1}%{?dist}
Summary:        QUASAR Terminal — native Rust remote access workspace

License:        Apache-2.0
URL:            https://github.com/qzartec/quasar
Source0:        %{name}-%{version}.tar.gz

Provides:       codebase-terminal = %{version}-%{release}
Obsoletes:      codebase-terminal < 6.28.0

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc
BuildRequires:  gcc-c++
BuildRequires:  cmake
BuildRequires:  desktop-file-utils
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
%setup -q

%build
export OPENSSL_NO_VENDOR=1
export QUASAR_RPM_RELEASE="%{release}"
cargo build --release -p quasar-terminal --locked --offline --target-dir "%{quasar_target_dir}"

%install
install -Dm0755 "%{quasar_target_dir}/release/quasar-terminal" %{buildroot}%{_bindir}/quasar-terminal
install -Dm0644 packaging/linux/quasar-terminal.desktop %{buildroot}%{_datadir}/applications/quasar-terminal.desktop
install -Dm0644 assets/codebase-256.png %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/codebase.png
install -Dm0644 packaging/README.md %{buildroot}%{_docdir}/%{name}/README.md
install -Dm0644 packaging/RELEASE-NOTES.md %{buildroot}%{_docdir}/%{name}/RELEASE-NOTES.md
install -Dm0644 AI-AGENT-GUIDE.md %{buildroot}%{_docdir}/%{name}/AI-AGENT-GUIDE.md
install -Dm0644 llms.txt %{buildroot}%{_docdir}/%{name}/llms.txt
install -Dm0644 LICENSE %{buildroot}%{_licensedir}/%{name}/LICENSE
install -Dm0644 LICENSE.txt %{buildroot}%{_licensedir}/%{name}/LICENSE.txt
install -Dm0644 NOTICE %{buildroot}%{_licensedir}/%{name}/NOTICE
install -Dm0644 assets/NOTICE-ASSETS.txt %{buildroot}%{_licensedir}/%{name}/NOTICE-ASSETS.txt
install -Dm0644 assets/NOTICE-Natural-Earth.txt %{buildroot}%{_licensedir}/%{name}/NOTICE-Natural-Earth.txt
%if 0%{?quasar_third_party:1}
install -Dm0644 "%{quasar_third_party}" %{buildroot}%{_licensedir}/%{name}/third-party.tar.gz
%endif
cp -a assets/licenses %{buildroot}%{_licensedir}/%{name}/assets
cp -a assets/license-sources %{buildroot}%{_docdir}/%{name}/asset-sources
desktop-file-validate %{buildroot}%{_datadir}/applications/quasar-terminal.desktop

%post
update-desktop-database &>/dev/null || :
gtk-update-icon-cache -q %{_datadir}/icons/hicolor &>/dev/null || :

%postun
update-desktop-database &>/dev/null || :
gtk-update-icon-cache -q %{_datadir}/icons/hicolor &>/dev/null || :

%files
%{_bindir}/quasar-terminal
%{_datadir}/applications/quasar-terminal.desktop
%{_datadir}/icons/hicolor/256x256/apps/codebase.png
%doc %{_docdir}/%{name}/
%license %{_licensedir}/%{name}/

%changelog
* Sat Dec 05 2026 Andrey Filatov <noreply@example.invalid> - 6.27.1-1
- Rename package to quasar-terminal (Apache-2.0) with Obsoletes/Provides for codebase-terminal.
