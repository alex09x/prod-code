#!/usr/bin/env python3
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""The install-mitts action runs a pinned, checked-in installer and downloads nothing."""

import hashlib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ACTION_DIR = ROOT / ".github" / "actions" / "install-mitts"
PINNED_SHA256 = "0d78aa8614ccf7ed7a03edb0ea9471efca55790ceebd1220a04e6ad4858fc638"
RAW_HOST = "raw." + "githubusercontent.com"


class InstallMittsTest(unittest.TestCase):
    def test_installer_matches_pinned_hash(self):
        digest = hashlib.sha256((ACTION_DIR / "install.sh").read_bytes()).hexdigest()
        self.assertEqual(digest, PINNED_SHA256)

    def test_action_runs_checked_in_copy(self):
        lines = (ACTION_DIR / "action.yml").read_text().splitlines()
        code = "\n".join(l for l in lines if not l.lstrip().startswith("#"))
        self.assertIn('sh "$GITHUB_ACTION_PATH/install.sh"', code)
        for word in ("curl", "wget", "http://", "https://"):
            self.assertNotIn(word, code)

    def test_no_raw_content_host_in_ci_files(self):
        offenders = []
        for base in (ROOT / ".github", ROOT / "scripts" / "ci"):
            for path in base.rglob("*"):
                if not path.is_file() or "__pycache__" in path.parts:
                    continue
                if RAW_HOST in path.read_text(errors="ignore"):
                    offenders.append(str(path.relative_to(ROOT)))
        self.assertEqual(offenders, [])


if __name__ == "__main__":
    unittest.main()
