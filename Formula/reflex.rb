class Reflex < Formula
  desc "Interactive split-screen Git diff & text editor TUI built in Rust + Ratatui"
  homepage "https://github.com/tafoya004/reflex"
  license "MIT"
  version "0.1.0"
  head "https://github.com/tafoya004/reflex.git", branch: "main"

  on_macos do
    on_arm do
      url "https://github.com/tafoya004/reflex/releases/download/v#{version}/reflex-aarch64-apple-darwin.tar.gz"
      sha256 "eb19ba6a582b86ad1fd3d977061ef873b7c6c213a92ca65da434345de3e0c4db"
    end
    on_intel do
      url "https://github.com/tafoya004/reflex/releases/download/v#{version}/reflex-x86_64-apple-darwin.tar.gz"
      sha256 "90e3273ec1cebb7ff179c18b3cb229607c253b71803f2b3384cfbc999f487a60"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/tafoya004/reflex/releases/download/v#{version}/reflex-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "2de9be33c3858808deb14f40510ddb940a5aacac590d9dd19ea6fcc2f2ebe128"
    end
    on_intel do
      url "https://github.com/tafoya004/reflex/releases/download/v#{version}/reflex-x86_64-unknown-linux-musl.tar.gz"
      sha256 "e8310e5fc065a7286d62bc38a8fef429831deb0cbb03eee789fc173a926e6797"
    end
  end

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
