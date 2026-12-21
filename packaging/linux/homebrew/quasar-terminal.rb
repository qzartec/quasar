class QuasarTerminal < Formula
  desc "Native Rust SSH/SFTP, RDP, VNC workspace with file manager, editor, and MCP"
  homepage "https://github.com/qzartec/quasar"
  version "6.41.0"
  license "Apache-2.0"

  on_linux do
    on_intel do
      url "https://github.com/qzartec/quasar/releases/download/v6.41.0-1.fc45/QUASAR-Terminal-6.41.0-x86_64.AppImage",
          using: :nounzip
      sha256 "50f0d78eb25a13582b8ad2d3eb2c1e267f660b8ed85c455aebae7f062b76c090"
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
