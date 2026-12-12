# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Regression test for scripts/ci/provision-apt.sh.

The hosted runner image's Microsoft apt repository answered 403, so `apt-get update` exited 100
and provisioning failed. The tests drive the helper with a fake apt-get and a temporary sources
tree.
"""

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
HELPER = HERE / "provision-apt.sh"

FAKE_APT_GET = r"""#!/usr/bin/env bash
# Fake apt-get. Records its arguments and whether an active Microsoft entry was on disk.
action=""
for arg in "$@"; do
    case "$arg" in update|install) action="$arg" ;; esac
done
echo "$action $*" >> "$FAKE_LOG"
if test "$action" = update; then
    present=no
    files=("$FAKE_SOURCES_LIST")
    for f in "$FAKE_SOURCES_LIST_D"/*.list "$FAKE_SOURCES_LIST_D"/*.sources; do files+=("$f"); done
    for f in "${files[@]}"; do
        test -f "$f" || continue
        if grep -Eq '^[[:space:]]*[^#[:space:]].*packages\.microsoft\.com' "$f"; then present=yes; fi
    done
    echo "microsoft_present=$present" >> "$FAKE_LOG"
    if test "$present" = yes; then
        echo "E: Failed to fetch https://packages.microsoft.com/repos/x/dists/y/InRelease  403  Forbidden" >&2
        echo "E: The repository is no longer signed." >&2
        exit 100
    fi
    if test -n "${FAKE_UNRELATED_FAIL:-}"; then
        echo "E: Failed to fetch https://mirror.example.org/dists/y/InRelease  503" >&2
        exit 100
    fi
    exit 0
fi
if test -n "${FAKE_INSTALL_FAIL:-}"; then
    echo "E: Unable to locate package" >&2
    exit 100
fi
exit 0
"""

# The apt step as provision-test-tools.sh had it before the helper existed.
PRE_FIX_STEP = r"""#!/usr/bin/env bash
set -euo pipefail
apt_options=(-o Acquire::Retries=3 -o Acquire::http::Timeout=30 -o Acquire::https::Timeout=30
    -o DPkg::Lock::Timeout=120)
packages=(ripgrep clangd)
sudo timeout 600 apt-get "${apt_options[@]}" update
sudo timeout 600 apt-get "${apt_options[@]}" install -y --no-install-recommends "${packages[@]}"
"""

MS_LIST = "deb [arch=amd64] https://packages.microsoft.com/repos/x y main\n"
MS_SOURCES = (
    "Types: deb\nURIs: https://packages.microsoft.com/repos/x\n"
    "Suites: y\nComponents: main\n"
)
OTHER = "deb http://archive.example.org/ubuntu noble main\n"


class Sandbox:
    def __init__(self, test):
        tmp = tempfile.TemporaryDirectory()
        test.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.sources_list = self.root / "sources.list"
        self.sources_dir = self.root / "sources.list.d"
        self.sources_dir.mkdir()
        self.log = self.root / "apt.log"
        self.sources_list.write_text(OTHER)
        fake = self.bin / "apt-get"
        fake.write_text(FAKE_APT_GET)
        fake.chmod(0o755)
        # `sudo` for the control script: a pass-through, as on a runner with passwordless sudo.
        sudo = self.bin / "sudo"
        sudo.write_text('#!/usr/bin/env bash\nexec "$@"\n')
        sudo.chmod(0o755)
        self.env = dict(
            os.environ,
            APT_GET=str(fake),
            APT_SUDO="",
            APT_SOURCES_LIST=str(self.sources_list),
            APT_SOURCES_LIST_D=str(self.sources_dir),
            FAKE_LOG=str(self.log),
            FAKE_SOURCES_LIST=str(self.sources_list),
            FAKE_SOURCES_LIST_D=str(self.sources_dir),
            PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}",
        )

    def run(self, *cmd, **env):
        return subprocess.run(
            list(cmd), env={**self.env, **env}, capture_output=True, text=True, timeout=60
        )

    def helper(self, *packages, **env):
        return self.run("bash", str(HELPER), *packages, **env)

    def log_lines(self):
        return self.log.read_text().splitlines() if self.log.exists() else []


class ProvisionAptTest(unittest.TestCase):
    def setUp(self):
        self.sb = Sandbox(self)

    def assert_installed(self, result):
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = self.sb.log_lines()
        self.assertIn("microsoft_present=no", lines)
        installs = [x for x in lines if x.startswith("install ")]
        self.assertEqual(len(installs), 1)
        self.assertTrue(installs[0].endswith("ripgrep clangd"), installs[0])

    def test_control_pre_fix_step_fails_with_microsoft_source(self):
        (self.sb.sources_dir / "microsoft.list").write_text(MS_LIST)
        script = self.sb.root / "pre-fix.sh"
        script.write_text(PRE_FIX_STEP)
        result = self.sb.run("bash", str(script))
        self.assertEqual(result.returncode, 100, result.stderr)
        self.assertIn("403", result.stderr)
        self.assertIn("microsoft_present=yes", self.sb.log_lines())

    def test_list_file_source(self):
        (self.sb.sources_dir / "microsoft.list").write_text(MS_LIST + OTHER)
        self.assert_installed(self.sb.helper("ripgrep", "clangd"))

    def test_deb822_sources_file(self):
        (self.sb.sources_dir / "microsoft.sources").write_text(MS_SOURCES)
        self.assert_installed(self.sb.helper("ripgrep", "clangd"))

    def test_main_sources_list_line(self):
        self.sb.sources_list.write_text(OTHER + MS_LIST)
        self.assert_installed(self.sb.helper("ripgrep", "clangd"))
        self.assertIn(OTHER.strip(), self.sb.sources_list.read_text())

    def test_unrelated_update_failure_is_tolerated(self):
        result = self.sb.helper("ripgrep", "clangd", FAKE_UNRELATED_FAIL="1")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("warning", result.stderr)
        self.assertTrue(any(x.startswith("install ") for x in self.sb.log_lines()))

    def test_install_failure_fails(self):
        result = self.sb.helper("ripgrep", "clangd", FAKE_INSTALL_FAIL="1")
        self.assertNotEqual(result.returncode, 0)

    def test_apt_options_on_update_and_install(self):
        self.assertEqual(self.sb.helper("ripgrep", "clangd").returncode, 0)
        options = (
            "-o Acquire::Retries=3 -o Acquire::http::Timeout=30 "
            "-o Acquire::https::Timeout=30 -o DPkg::Lock::Timeout=120"
        )
        calls = [x for x in self.sb.log_lines() if x.startswith(("update ", "install "))]
        self.assertEqual(len(calls), 2)
        for call in calls:
            self.assertIn(options, call)
        self.assertIn("-y --no-install-recommends", calls[1])
        text = HELPER.read_text()
        self.assertEqual(text.count("timeout 600"), 1)  # shared by update and install via run()

    def test_no_packages_prints_usage(self):
        result = self.sb.helper()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("usage", result.stderr)

    def test_provision_test_tools_uses_helper(self):
        text = (HERE / "provision-test-tools.sh").read_text()
        self.assertIn("provision-apt.sh", text)
        self.assertNotIn("apt-get", text)


if __name__ == "__main__":
    unittest.main()
