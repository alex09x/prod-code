#!/usr/bin/env python3
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Check the six exact download names and refusal of incomplete releases."""
import tempfile
import unittest
from pathlib import Path

from homebrew import render
from publish import EXPECTED, digest


class Tap(unittest.TestCase):
    def test_all_platforms_and_both_roles(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            for name in EXPECTED:
                (root / name).write_text(name)
            manifest = root / "SHA256SUMS"
            manifest.write_text("".join(f"{digest(root / n)}  {n}\n" for n in EXPECTED))
            formula = render("v0.4.0", root)
            for name in EXPECTED:
                self.assertIn(f'/v0.4.0/{name}"', formula)
                self.assertIn(digest(root / name), formula)
            self.assertNotIn("x86_64-apple", formula)
            self.assertNotIn("service do", formula)
            # Homebrew runs post_install away from the user's home directory, where agent
            # profiles are. The formula names the command instead.
            self.assertNotIn("post_install", formula)
            self.assertIn("def caveats", formula)
            self.assertIn("prod-code skill install", formula)
            with self.assertRaises(ValueError):
                render("latest", root)
            item = root / min(EXPECTED)
            item.write_text("changed")
            with self.assertRaisesRegex(ValueError, "checksum"):
                render("v0.4.0", root)
            item.unlink()
            with self.assertRaises(FileNotFoundError):
                render("v0.4.0", root)
