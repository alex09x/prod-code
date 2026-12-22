# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Exercise the documented installer and a private, short-lived loopback gateway.

With SMOKE_RECORD the result of the first call is written there, with the checksums of the
installed programs."""
import hashlib
import json
import os
import re
import socket
import subprocess as sp
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def smoke(work, tag, demo):
    env = {k: v for k, v in os.environ.items() if not k.startswith("PROD_CODE_")}
    # A home of its own from the start: the installer adds a skill to the agents it finds there.
    env.update(VERSION=tag, PROD_CODE_INSTALL_DIR=str(work), PATH=f"{work}:{env['PATH']}",
               HOME=str(work), XDG_CONFIG_HOME=str(work / "config"))
    for role in ("client", "server"):
        sp.run(["sh", ROOT / "scripts/packaging/install.sh", role],
               cwd=work, env=env, check=True, timeout=180)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        address = sock.getsockname()
    endpoint = f"127.0.0.1:{address[1]}"
    env.update(PROD_CODE_REMOTE=endpoint, PROD_CODE_PIN_NODE="remote")
    gateway = sp.Popen([work / "prod-code-server", "--bind", endpoint,
                        "--storage", work / "storage"], cwd=work, env=env)
    try:
        for _ in range(100):
            if gateway.poll() is not None:
                raise RuntimeError("gateway exited during startup")
            try:
                with socket.create_connection(address, timeout=1):
                    break
            except OSError:
                time.sleep(0.1)
        else:
            raise TimeoutError("gateway did not start")
        sp.run([work / "prod-code", "status"], cwd=work, env=env, check=True, timeout=30)
        first_call(work, env, tag)
        if demo:
            exercise(work, env)
    finally:
        gateway.terminate()
        try:
            gateway.wait(timeout=10)
        except sp.TimeoutExpired:
            gateway.kill()
            gateway.wait()


def mcp(work, env, project, tool, arguments):
    """The server's name and version, its tools and the answer of one call, over stdio."""
    requests = [
        {"id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": {"name": "demo", "version": "1"}}},
        {"method": "notifications/initialized"},
        {"id": 2, "method": "tools/list", "params": {}},
        {"id": 3, "method": "tools/call", "params": {"name": tool, "arguments": arguments}},
    ]
    data = "".join(json.dumps(dict(req, jsonrpc="2.0")) + "\n" for req in requests)
    output = sp.check_output([work / "prod-code", "mcp"], input=data,
                             cwd=project, env=env, text=True, timeout=60)
    replies = {r.get("id"): r.get("result") for r in map(json.loads, output.splitlines())}
    return replies[1]["serverInfo"], [t["name"] for t in replies[2]["tools"]], replies[3]


def first_call(work, env, tag):
    """The first thing an agent does: code_search in a small repository. Needs no compiler."""
    project = work / "first-call"
    project.mkdir()
    (project / "intervals.py").write_text(
        'def merge(intervals):\n    """Merge overlapping line intervals."""\n'
        "    return sorted(intervals)\n")
    (project / "README.md").write_text("# Demo\n")
    sp.run(["git", "init", "-q"], cwd=project, env=env, check=True)
    sp.run(["git", "add", "-A"], cwd=project, env=env, check=True)
    arguments = {"query": "merge overlapping line intervals", "files": True, "limit": 3}
    server, tools, answer = mcp(work, env, project, "code_search", arguments)
    text = answer["content"][0]["text"]
    record = {
        "tag": tag, "commit": os.environ.get("RELEASE_COMMIT"),
        "ci_run": os.environ.get("CI_RUN"), "platform": f"{sys.platform} {os.uname().machine}",
        "sha256": {name: hashlib.sha256((work / name).read_bytes()).hexdigest()
                   for name in ("prod-code", "prod-code-server")},
        "server": server, "tools": len(tools), "call": "code_search", "answer": text,
    }
    print(json.dumps(record, indent=1, ensure_ascii=False), flush=True)
    if path := os.environ.get("SMOKE_RECORD"):
        Path(path).write_text(json.dumps(record, indent=1, ensure_ascii=False) + "\n")
    if server["version"] != tag.removeprefix("v"):
        raise RuntimeError(f"the MCP server says {server['version']}")
    if answer.get("isError") or " 1. intervals.py:" not in text:
        raise RuntimeError("code_search did not find the file")


def exercise(work, env):
    guide = (ROOT / "README.md").read_text()
    blocks = re.findall(r"```sh\n(.*?)\n```", guide, re.DOTALL)
    setup, test = blocks[3].rsplit("\n", 1)
    sp.run(["sh", "-ec", setup], env=env, cwd=work, check=True)
    project = work / "pc-demo"

    def run(command, success=True):
        start = time.monotonic()
        proc = sp.run(command.split(), env=env, cwd=project, stdout=sp.PIPE, check=False,
                      stderr=sp.STDOUT, text=True, timeout=120)
        print(command, round(time.monotonic() - start, 2), proc.stdout, flush=True)
        if (proc.returncode == 0) != success:
            raise RuntimeError(f"unexpected exit {proc.returncode} from {command}")
        return proc.stdout

    if "got 5" not in run(test, False):
        raise RuntimeError("expected the example assertion to fail")
    if "double.go" not in run(blocks[4]):
        raise RuntimeError("did not find Double")
    answer = mcp(work, env, project, "code_definition", {"symbol": "Double"})[2]
    print(answer, flush=True)
    if "double.go" not in str(answer):
        raise RuntimeError("MCP definition missing")
    (project / "double.go").write_text("package demo\nfunc Double(n int) int { return n * 2 }\n")
    run(blocks[5])


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as tmp:
        smoke(Path(tmp), sys.argv[1], "--demo" in sys.argv[2:])
