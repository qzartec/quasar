class QuasarTerminal < Formula
  desc "Native Rust remote workspace for SSH/SFTP, RDP, VNC, tunnels, and file management"
  homepage "https://github.com/qzartec/quasar"
  version "6.37.0"
  license "Apache-2.0"

  on_linux do
    on_intel do
      url "https://github.com/qzartec/quasar/releases/download/v6.37.0-1.fc45/QUASAR-Terminal-6.37.0-x86_64.AppImage",
          using: :nounzip
      sha256 "ac47f2c79cfbdf50e8636cb475d0905c800f7a0cbd3becd53a5e7201a64f8b57"
    end
  end

  def install
    bin.install "QUASAR-Terminal-#{version}-x86_64.AppImage" => "quasar-terminal"
    chmod 0755, bin/"quasar-terminal"
  end

  test do
    assert_path_exists bin/"quasar-terminal"
    assert_predicate bin/"quasar-terminal", :executable?
  end
end
