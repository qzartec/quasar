class QuasarTerminal < Formula
  desc "Native Rust remote workspace for SSH/SFTP, RDP, VNC, tunnels, and file management"
  homepage "https://github.com/qzartec/quasar"
  version "6.39.0"
  license "Apache-2.0"

  on_linux do
    on_intel do
      url "https://github.com/qzartec/quasar/releases/download/v6.39.0-1.fc45/QUASAR-Terminal-6.39.0-x86_64.AppImage",
          using: :nounzip
      sha256 "3b314bc40a0a9d6ee1b2e85c0c460f999c5d9371c21655b6f3ef50bf40c6cec4"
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
