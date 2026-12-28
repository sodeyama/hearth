class Hearth < Formula
  desc "Share compute and track open AI experiments with a trusted group"
  homepage "https://github.com/sodeyama/hearth"
  url "https://github.com/sodeyama/hearth/releases/download/v0.1.0/hearth-0.1.0-aarch64-apple-darwin.tar.gz"
  version "0.1.0"
  sha256 "405f6b6ba395174ddbcb614ab602dccf4d432250b1cf0b470a24ca8520fd95ea"
  license "Apache-2.0"

  depends_on arch: :arm64
  depends_on :macos

  def install
    bin.install "hearth", "hearthd"
    pkgshare.install "examples"
    doc.install "THIRD-PARTY.txt", "COPYRIGHT-library.html"
  end

  test do
    assert_equal "hearth #{version}", shell_output("#{bin}/hearth --version").strip
    assert_equal "hearthd #{version}", shell_output("#{bin}/hearthd --version").strip
    assert_match "First run", shell_output("#{bin}/hearth tui --once --identity missing.key")
    assert_match "sample data", shell_output("#{bin}/hearth tui --demo idle --once")
    system bin/"hearth", "validate", pkgshare/"examples/dry-run.hearth.toml"
  end
end
