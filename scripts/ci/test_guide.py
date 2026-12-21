# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Exercise the release docs and installer offline with disposable assets."""
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

from check_guide import ROOT, distribution, guides
from publish import EXPECTED, digest


class GuideTests(unittest.TestCase):
    def test_staged(self):
        guides()
        with tempfile.TemporaryDirectory() as directory:
            stage = Path(directory)
            for asset in EXPECTED:
                (stage / asset).write_text(asset)
            (stage / "SHA256SUMS").write_text("".join(
                f"{digest(stage / name)}  {name}\n" for name in sorted(EXPECTED)))
            distribution(stage)
            (stage / min(EXPECTED)).write_text("damaged")
            with self.assertRaisesRegex(ValueError, "checksums"):
                distribution(stage)

    def test_install(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            env = dict(os.environ, PATH=f"{root}:{os.environ['PATH']}",
                       PROD_CODE_INSTALL_DIR=str(root), VERSION="v1.2.3")
            env.pop("PROD_CODE_ASSET_URL", None)
            env.pop("PROD_CODE_INSTALL_SKILLS", None)
            for command, body in {
                "uname": 'case "$1" in -s) echo Linux ;; -m) echo x86_64 ;; esac',
                "curl": 'cp "assets/${4##*/}" "$6"',
            }.items():
                (root / command).write_text("#!/bin/sh\n" + body + "\n")
                (root / command).chmod(0o755)
            assets = root / "assets"
            assets.mkdir()
            for role, name in (("server", "prod-code-server"), ("client", "prod-code")):
                asset = assets / f"{name}-x86_64-unknown-linux-gnu"
                asset.write_text(
                    '#!/bin/sh\nif [ "$*" = "skill install" ]; then echo "$0" >> skills; fi\n'
                    f"echo log\necho {name} 1.2.3\n")
                checksums = assets / "SHA256SUMS"
                checksums.write_text(f"{digest(asset)}  {asset.name}\n")
                cmd = ["sh", ROOT / "scripts/packaging/install.sh", role]
                subprocess.run(cmd, cwd=root, env=env, check=True)
                installed = (root / name).read_bytes()
                self.assertEqual(installed, asset.read_bytes())
                calls = root / "skills"
                if role == "server":
                    self.assertFalse(calls.exists())
                else:
                    subprocess.run(cmd, cwd=root, env={**env, "PROD_CODE_INSTALL_SKILLS": "0"},
                                   check=True)
                    self.assertEqual(calls.read_text().splitlines(), [str(root / name)])
                asset.write_text("#!/bin/sh\ntouch unsafe\n")
                proc = subprocess.run(cmd, cwd=root, env=env, capture_output=True, check=False)
                self.assertNotEqual(proc.returncode, 0)
                self.assertIn(b"SHA256", proc.stderr)
                self.assertFalse((root / "unsafe").exists())
                self.assertEqual((root / name).read_bytes(), installed)
