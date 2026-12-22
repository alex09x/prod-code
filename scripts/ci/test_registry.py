# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
import json
import unittest
from pathlib import Path

import registry

TEXT = json.dumps({"name": "n", "description": "d", "version": "1.2.3",
                   "websiteUrl": "https://example.org/blob/main/guide.md"})


def entry(status="active", **changes):
    server = {**registry.manifest("v1.2.3", TEXT), **changes}
    return {"server": server, "_meta": {registry.OFFICIAL: {"status": status}}}


class Registry(unittest.TestCase):
    def test_the_manifest_belongs_to_the_tag(self):
        self.assertEqual(registry.manifest("v1.2.3", TEXT)["websiteUrl"],
                         "https://example.org/blob/v1.2.3/guide.md")
        for tag in ("v1.2.4", "main", "1.2.3"):
            with self.assertRaises(SystemExit):
                registry.manifest(tag, TEXT)

    def test_the_repository_descriptor_can_be_published(self):
        text = (Path(__file__).resolve().parents[2] / "server.json").read_text()
        version = json.loads(text)["version"]
        self.assertEqual(registry.manifest(f"v{version}", text)["version"], version)

    def test_every_difference_is_named(self):
        wanted = registry.manifest("v1.2.3", TEXT)
        self.assertEqual(registry.differences(wanted, entry()), [])
        self.assertIn("not in the registry", registry.differences(wanted, None)[0])
        lines = registry.differences(wanted, entry("deprecated", version="1.2.2", title="t"))
        self.assertEqual([line.split(":")[0] for line in lines], ["title", "version", "status"])


if __name__ == "__main__":
    unittest.main()
