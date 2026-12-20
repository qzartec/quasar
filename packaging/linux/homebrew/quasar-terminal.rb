class QuasarTerminal < Formula
  desc "Native Rust remote workspace for SSH/SFTP, RDP, VNC, tunnels, and file management"
  homepage "https://github.com/qzartec/quasar"
  version "6.40.0"
  license "Apache-2.0"

  on_linux do
    on_intel do
      url "https://github.com/qzartec/quasar/releases/download/v6.40.0-1.fc45/QUASAR-Terminal-6.40.0-x86_64.AppImage",
          using: :nounzip
      sha256 "e108c83834a9c9e3274b53bab241f68eaba4f86a4ccc8c8adf2cf6069c2072f7"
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
