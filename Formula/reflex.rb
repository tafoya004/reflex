class Reflex < Formula
  desc "Interactive split-screen Git diff & text editor TUI built in Rust + Ratatui"
  homepage "https://github.com/tafoya004/reflex"
  license "MIT"
  version "0.1.0"
  head "https://github.com/tafoya004/reflex.git", branch: "main"

  on_macos do
    on_arm do
      url "https://github.com/tafoya004/reflex/releases/download/v#{version}/reflex-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_MACOS_ARM64_SHA256"
    end
    on_intel do
      url "https://github.com/tafoya004/reflex/releases/download/v#{version}/reflex-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_MACOS_X86_64_SHA256"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/tafoya004/reflex/releases/download/v#{version}/reflex-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_LINUX_ARM64_SHA256"
    end
    on_intel do
      url "https://github.com/tafoya004/reflex/releases/download/v#{version}/reflex-x86_64-unknown-linux-musl.tar.gz"
      sha256 "REPLACE_WITH_LINUX_X86_64_SHA256"
    end
  end

  # When installing `--HEAD`, build directly from source with Rust.
  depends_on "rust" => :build if build.head?

  def install
    if build.head?
      system "cargo", "install", *std_cargo_args
    else
      bin.install "reflex"
    end
  end

  test do
    assert_match "reflex", shell_output("#{bin}/reflex --version")
  end
end
