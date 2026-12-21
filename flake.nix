{
  description = "QUASAR Terminal - native Rust remote workspace for SSH/SFTP, RDP, VNC, tunnels, file management, network tools, and opt-in AI agent control";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };
      lib = pkgs.lib;

      runtimeLibs = with pkgs; [
        alsa-lib
        dbus
        gtk3
        libGL
        libcanberra-gtk3
        libsecret
        libxkbcommon
        openssl
        wayland
        webkitgtk_4_1
        xorg.libX11
        xorg.libXcursor
        xorg.libXi
        xorg.libXrandr
        xorg.libxcb
      ];

      runtimeBins = with pkgs; [
        iputils
        openssh
        xorg.xauth
      ];

      quasar-terminal = pkgs.rustPlatform.buildRustPackage {
        pname = "quasar-terminal";
        version = "6.42.0";

        src = lib.cleanSource ./.;

        cargoLock = {
          lockFile = ./Cargo.lock;
          allowBuiltinFetchGit = true;
        };

        dontUseCmakeConfigure = true;

        cargoBuildFlags = [ "-p" "quasar-terminal" ];

        nativeBuildInputs = with pkgs; [
          cmake
          gnumake
          makeWrapper
          perl
          pkg-config
          wrapGAppsHook3
        ];

        buildInputs = runtimeLibs;

        OPENSSL_NO_VENDOR = 1;

        postInstall = ''
          install -Dm0644 packaging/linux/quasar-terminal.desktop \
            "$out/share/applications/quasar-terminal.desktop"
          install -Dm0644 packaging/linux/io.github.qzartec.QuasarTerminal.metainfo.xml \
            "$out/share/metainfo/io.github.qzartec.QuasarTerminal.metainfo.xml"
          install -Dm0644 assets/codebase-256.png \
            "$out/share/icons/hicolor/256x256/apps/codebase.png"
          install -Dm0644 AI-AGENT-GUIDE.md "$out/share/doc/quasar-terminal/AI-AGENT-GUIDE.md"
          install -Dm0644 llms.txt "$out/share/doc/quasar-terminal/llms.txt"
          install -Dm0644 LICENSE "$out/share/licenses/quasar-terminal/LICENSE"
          install -Dm0644 NOTICE "$out/share/licenses/quasar-terminal/NOTICE"
        '';

        preFixup = ''
          gappsWrapperArgs+=(
            --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath runtimeLibs}"
            --prefix PATH : "${lib.makeBinPath runtimeBins}"
          )
        '';

        meta = with lib; {
          description = "QUASAR Terminal - native Rust remote workspace for SSH/SFTP, RDP, VNC, tunnels, file management, network tools, and opt-in AI agent control";
          homepage = "https://github.com/qzartec/quasar";
          license = licenses.asl20;
          mainProgram = "quasar-terminal";
          platforms = [ "x86_64-linux" ];
        };
      };
    in
    {
      packages.${system} = {
        inherit quasar-terminal;
        default = quasar-terminal;
      };

      apps.${system} = {
        quasar-terminal = {
          type = "app";
          program = "${quasar-terminal}/bin/quasar-terminal";
        };
        default = self.apps.${system}.quasar-terminal;
      };

      devShells.${system}.default = pkgs.mkShell {
        inputsFrom = [ quasar-terminal ];
        packages = runtimeBins;
        OPENSSL_NO_VENDOR = 1;
        LD_LIBRARY_PATH = lib.makeLibraryPath runtimeLibs;
      };
    };
}
