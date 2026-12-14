# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Run a user-owned trial until the SSH channel closes."""

import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time


def stop(_signum, _frame):
    raise SystemExit(1)


def main(port, version, language, installer, storage):
    home = Path.home()
    paths = [home / p for p in [".local/bin", ".cargo/bin", "go/bin", ".local/go/bin"]]
    os.environ["PATH"] = os.pathsep.join([*map(str, paths), "/opt/homebrew/bin", "/usr/local/bin", os.environ["PATH"]])
    tools = {"go": ["go", "gopls"], "rust": ["mitts", "cargo", "ridx", "ridx-driver"]}
    missing = [p for p in ["curl", *tools.get(language, [])] if not shutil.which(p)]
    if missing:
        sys.exit("Install on the gateway first: " + ", ".join(missing))
    free = shutil.disk_usage(home).free
    if free < 512 * 1024 * 1024:
        sys.exit("Less than 512 MiB free in the home directory")
    with socket.socket() as check:
        try:
            check.bind(("127.0.0.1", port))
        except OSError:
            sys.exit("Gateway port unavailable. Choose another --gateway-port")
    base = home / ".local/share/prod-code/trials"
    base.mkdir(mode=0o700, parents=True, exist_ok=True)
    parent = Path(storage) if storage else base
    if not parent.is_absolute() or not parent.is_dir() or not os.access(parent, os.W_OK | os.X_OK):
        sys.exit("--storage requires an existing writable directory on the SSH host")
    env = {k: v for k, v in os.environ.items() if not k.startswith("PROD_CODE_")}
    dest = base / version
    binary = dest / "prod-code-server"
    env.update(PROD_CODE_INSTALL_DIR=str(dest), VERSION=version, PROD_CODE_PEERS="")
    subprocess.run(["sh", "-s", "--", "server"], input=installer, text=True, env=env,
                   check=True, timeout=180, stdout=sys.stderr)
    with tempfile.TemporaryDirectory(dir=parent, prefix="prod-code-trial-") as work:
        address = "127.0.0.1:" + str(port)
        server = subprocess.Popen([binary, "--bind", address, "--storage", str(Path(work) / "workspaces")],
                                  stdin=subprocess.DEVNULL, stdout=sys.stderr, env=env, cwd=work)
        try:
            for _ in range(150):
                if server.poll() is not None:
                    sys.exit("Gateway exited before startup")
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=0.2):
                        break
                except OSError:
                    time.sleep(0.1)
            else:
                sys.exit("Gateway did not start")
            print("PROD_CODE_READY", server.pid, flush=True)
            import select
            while server.poll() is None:
                if select.select([sys.stdin], [], [], 1)[0]:
                    return
            sys.exit("Gateway stopped unexpectedly")
        finally:
            if server.poll() is None:
                server.terminate()
                try:
                    server.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait()


for sig in (signal.SIGHUP, signal.SIGTERM, signal.SIGINT):
    signal.signal(sig, stop)
main(int(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4], sys.argv[5])
