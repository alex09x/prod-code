#!/usr/bin/env python3
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Build the tap input only from a complete, verified public release."""
import re
import subprocess
import sys
import tempfile
from pathlib import Path

from publish import EXPECTED, TRIPLETS, digest


def render(tag, root):
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError("invalid release tag")
    hashes = {name: digest(root / name) for name in EXPECTED}
    expected = sorted(f"{checksum}  {name}" for name, checksum in hashes.items())
    if sorted((root / "SHA256SUMS").read_text().splitlines()) != expected:
        raise ValueError("release checksum set differs")

    def pair(triple):
        url = f"https://github.com/alex09x/prod-code/releases/download/{tag}"
        client = f"prod-code-{triple}"
        server = f"prod-code-server-{triple}"
        return f'''url "{url}/{client}", using: :nounzip
sha256 "{hashes[client]}"
resource "gateway" do
  url "{url}/{server}", using: :nounzip
  sha256 "{hashes[server]}"
end'''

    from textwrap import indent
    linux, arm, apple = TRIPLETS
    return f'''class ProdCode < Formula
  desc "Run code navigation and builds on registered workers"
  homepage "https://prod.codes/prod-code/"
  version "{tag[1:]}"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    depends_on arch: :arm64
{indent(pair(apple), "    ")}
  end

  on_linux do
    on_intel do
{indent(pair(linux), "      ")}
    end
    on_arm do
{indent(pair(arm), "      ")}
    end
  end

  def install
    bin.install Dir["prod-code-*"].fetch(0) => "prod-code"
    resource("gateway").stage do
      bin.install Dir["prod-code-server-*"].fetch(0) => "prod-code-server"
    end
  end

  def post_install
    return if ENV["PROD_CODE_INSTALL_SKILLS"] == "0"
    return unless quiet_system bin/"prod-code", "skill", "--help"

    opoo "Check prod-code skill status" unless system_command(bin/"prod-code", args: ["skill", "install"]).success?
  end

  test do
    assert_match version.to_s, shell_output("#{{bin}}/prod-code --version")
    assert_match version.to_s, shell_output("#{{bin}}/prod-code-server --version")
  end
end
'''


if __name__ == "__main__":
    tag = sys.argv[1]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        subprocess.run(["gh", "release", "download", tag, "--repo", "alex09x/prod-code",
                        "--dir", tmp], check=True)
        formula = render(tag, root)
        subprocess.run(["ruby", "-c"], input=formula, text=True, check=True)
        Path("prod-code.rb").write_text(formula)
