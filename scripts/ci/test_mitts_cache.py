#!/usr/bin/env python3
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""cache.yml alone writes caches, only from main, and its entries match what CI looks up."""

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github" / "workflows"
RAW_HOST = "raw." + "githubusercontent.com"


def workflow(name):
    return (WORKFLOWS / name).read_text()


def top_level_env(text):
    block = re.search(r"^env:\n((?:  .+\n)+)", text, re.MULTILINE)[1]
    return dict(re.findall(r"^  (\w+): '?([^'\n]+)'?$", block, re.MULTILINE))


class MittsCacheTest(unittest.TestCase):
    def test_only_the_cache_workflow_saves(self):
        writers = [p.name for p in WORKFLOWS.glob("*.yml") if "mitts/save@" in p.read_text()]
        self.assertEqual(writers, ["cache.yml"])

    def test_only_main_writes_the_other_entries(self):
        # actions/cache saves after every miss, so each pull request left its own copies.
        for path in WORKFLOWS.glob("*.yml"):
            text = path.read_text()
            self.assertNotIn("actions/cache@", text, path.name)
            if path.name != "cache.yml":
                self.assertNotIn("actions/cache/save@", text, path.name)
        steps = re.split(r"\n      - ", workflow("cache.yml"))
        saves = [step for step in steps if "actions/cache/save@" in step]
        self.assertEqual(len(saves), 3)
        for step in saves:
            self.assertIn("github.ref == 'refs/heads/main'", step)

    def test_ci_looks_up_the_keys_that_main_saves(self):
        def keys(name, action):
            steps = re.split(r"\n      - ", workflow(name))
            return {re.search(r"\n +key: (.+)", step)[1] for step in steps if action in step}

        saved = keys("cache.yml", "actions/cache/save@")
        self.assertEqual(len(saved), 3)
        self.assertEqual(keys("ci.yml", "actions/cache/restore@"), saved)
        self.assertEqual(keys("cache.yml", "actions/cache/restore@"), saved)

    def test_no_workflow_lists_the_inside_of_the_store(self):
        # A list of store directories stopped matching when Mitts changed its layout, and every
        # job then compiled all its units although a cache had been restored.
        for path in WORKFLOWS.glob("*.yml"):
            for part in ("mitts-cache/", "cas/objects", "key: mitts-"):
                self.assertNotIn(part, path.read_text(), path.name)

    def test_cache_and_ci_build_with_the_same_settings(self):
        ci, cache = top_level_env(workflow("ci.yml")), top_level_env(workflow("cache.yml"))
        keyed = [k for k in ci if k.startswith("CARGO_") or k == "RUSTUP_TOOLCHAIN"]
        self.assertGreater(len(keyed), 1)
        self.assertEqual({k: ci[k] for k in keyed}, cache)

    def test_cache_runs_on_the_images_of_the_jobs_that_restore_it(self):
        def images(text):
            return set(re.findall(r"runs-on: (\S+)", text))

        self.assertEqual(images(workflow("cache.yml")), images(workflow("ci.yml")))

    def test_shard_dependencies_are_built_per_package(self):
        # Cargo unifies features over the selected packages, so --workspace makes other units.
        runs = re.findall(r"mitts test .*", workflow("cache.yml"))
        self.assertTrue(runs)
        for run in runs:
            self.assertIn(" -p ", run)
            self.assertNotIn("--workspace", run)

    def test_release_builds_restore_nothing(self):
        steps = re.findall(r"uses: alex09x/mitts@v0\n(.*\n.*\n)", workflow("release.yml"))
        self.assertTrue(steps)
        for step in steps:
            self.assertIn("cache: 'false'", step)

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
