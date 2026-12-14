#!/usr/bin/env python3
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Exercise the native worker and coordinator without touching a user's registry."""

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def check(binaries):
    client = binaries.resolve() / "prod-code"
    with tempfile.TemporaryDirectory(prefix="pc-", dir="/tmp") as tmp:
        home = Path(tmp)
        env = {k: v for k, v in os.environ.items() if not k.startswith("PROD_CODE_")}
        env.update(HOME=tmp, XDG_CONFIG_HOME=tmp + "/config", PROD_CODE_NO_ADMISSION="true")

        def run(*args, success=True):
            proc = subprocess.run([client, *args], cwd=home, env=env, text=True,
                                  capture_output=True, timeout=30)
            if (proc.returncode == 0) != success:
                raise RuntimeError(f"{args}: {proc.returncode} {proc.stderr}")
            return proc.stdout

        def ready():
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                text = run("node", "list")
                if " unix ready " in text or " unix busy " in text:
                    if len(text.splitlines()) != 1:
                        raise RuntimeError("repeat registration created a duplicate")
                    report = json.loads(run("status", "--json"))
                    if report["server_pid"] > 0:
                        return report
                time.sleep(0.5)
            raise RuntimeError(f"no worker snapshot: {text}")

        if "No registered workers" not in run("node", "list"):
            raise RuntimeError("unexpected initial registration")
        # Render real launchd/systemd files in an isolated home. Never reconfigure
        # the host's systemd user manager while checking a release.
        if sys.platform == "darwin":
            unit = home / "Library/LaunchAgents/codes.prod.coordinator.plist"
            verify = ["plutil", "-lint"]
        else:
            unit = home / "config/systemd/user/prod-code-coordinator.service"
            shim = home / "systemctl"
            shim.write_text('#!/bin/sh\ntest "$1" = --user\n')
            shim.chmod(0o700)
            env["PATH"] = tmp + ":" + env["PATH"]
            env["XDG_RUNTIME_DIR"] = tmp
            verify = ["systemd-analyze", "--user", "verify"]
        run("node", "autostart", "enable")
        saved = unit.read_bytes()
        run("node", "autostart", "enable")
        if saved != unit.read_bytes():
            raise RuntimeError("second login setup rewrote the service differently")
        subprocess.run([*verify, unit], cwd=home, env=env, check=True, timeout=15)
        run("node", "autostart", "disable")
        if unit.exists():
            raise RuntimeError("login definition left after disable")
        try:
            run("node", "add", "--local")
            first = ready()
            run("node", "add", "--local")
            if ready()["server_pid"] != first["server_pid"]:
                raise RuntimeError("duplicate registration restarted the worker")
            run("node", "restart")
            if ready()["server_pid"] == first["server_pid"]:
                raise RuntimeError("restart retained the old worker")
            env["PROD_CODE_NODE"] = "unregistered"
            run("status", "--json", success=False)
            run("node", "remove", "local")
        finally:
            run("node", "stop")
        if list((home / ".prod-code/nodes").glob("*.sock")):
            raise RuntimeError("worker sockets left after shutdown")
        print("Local worker registration, restart, selection and shutdown passed")


if __name__ == "__main__":
    check(Path(sys.argv[1]))
