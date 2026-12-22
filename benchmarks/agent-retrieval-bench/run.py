#!/usr/bin/env python3
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Rank the files of the released Agent Retrieval Bench snapshots with prod-code.

One MCP `code_search` call per sample. Only the sample's query, id, repository and base commit
are read; gold labels stay in the file. Each snapshot gets a new gateway and empty storage.
"""
import argparse
import contextlib
import json
import os
import re
import select
import shutil
import socket
import subprocess
import tempfile
import time
from pathlib import Path

TASKS = ["trace2code", "comment2context", "code2test", "edit2ripple"]
FILE_HIT = re.compile(r"(?m)^ *\d+\. (.+?):\d+  ")
SYMBOL_HIT = re.compile(r"(?m)^ *\d+\. \[[^\]\n]+\] [^\n]*?  ([^\n]+?):\d+$")


def cases(data):
    """Samples grouped by corpus file, without anything that could reveal the answer."""
    groups = {}
    for task in TASKS:
        with open(data / f"benchmark/v2_{task}/samples.jsonl", encoding="utf-8") as lines:
            for row in map(json.loads, lines):
                corpus = (data / "corpus" / f"v2_{task}" / row["repo"].replace("/", "__")
                          / f"{row['base_commit']}.chunks.jsonl")
                groups.setdefault(corpus, []).append({
                    "sample_id": row["id"], "task": task, "repo": row["repo"],
                    "base_commit": row["base_commit"],
                    # The text ARB's query_text_for_eval gives to its own baselines.
                    "query": json.dumps(row["query"], ensure_ascii=False, sort_keys=True)})
    return groups


def write_snapshot(folder, corpus):
    """The released file texts as a Git checkout with no commit, so no history is available."""
    paths = set()
    with open(corpus, encoding="utf-8") as lines:
        for row in map(json.loads, lines):
            if row["kind"] != "file" or row["path"] in paths:
                continue
            target = folder / row["path"]
            if not target.resolve().is_relative_to(folder.resolve()) or ".git" in target.parts:
                raise ValueError(f"unsafe path {row['path']}")
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(row["text"], encoding="utf-8")
            paths.add(row["path"])
    env = {"PATH": "/usr/bin:/bin", "HOME": str(folder.parent), "GIT_CONFIG_NOSYSTEM": "1"}
    for args in (["init", "-q", "--template="],
                 ["-c", "core.autocrlf=false", "add", "--force", "--all"]):
        subprocess.run(["git", *args], cwd=folder, env=env, check=True)
    return paths


@contextlib.contextmanager
def gateway(server, base, log):
    for name in ("home", "storage", "tmp", "bin"):
        (base / name).mkdir()
    # Only git is on PATH: no language server, compiler or ripgrep takes part.
    (base / "bin/git").symlink_to(shutil.which("git"))
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        address = "127.0.0.1:%d" % probe.getsockname()[1]
    env = {"HOME": str(base / "home"), "PATH": str(base / "bin"), "TMPDIR": str(base / "tmp"),
           "LANG": "C.UTF-8", "RUST_LOG": "warn", "GIT_CONFIG_NOSYSTEM": "1"}
    process = subprocess.Popen([server, "--bind", address, "--storage", str(base / "storage")],
                               env=env, cwd=base, stdout=log, stderr=log)
    try:
        for _ in range(200):
            if process.poll() is not None:
                raise RuntimeError("the gateway exited")
            with contextlib.suppress(OSError):
                socket.create_connection(("127.0.0.1", int(address.split(":")[1])), 0.2).close()
                break
            time.sleep(0.05)
        yield address, env, process.pid
    finally:
        process.terminate()
        try:
            process.wait(10)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


@contextlib.contextmanager
def mcp(client, address, env, folder, log):
    process = subprocess.Popen([client, "mcp", "--remote", address, "--pin-node", "remote"],
                               cwd=folder, env=env, stdin=subprocess.PIPE,
                               stdout=subprocess.PIPE, stderr=log, bufsize=0)
    last = 0

    def call(method, params, reply=True, limit=300):
        nonlocal last
        last += 1
        message = {"jsonrpc": "2.0", "method": method, "params": params}
        if reply:
            message["id"] = last
        process.stdin.write((json.dumps(message) + "\n").encode())
        deadline = time.monotonic() + limit
        buffer = b""
        while reply:
            if not select.select([process.stdout], [], [], max(0, deadline - time.monotonic()))[0]:
                raise TimeoutError(method)
            part = os.read(process.stdout.fileno(), 1 << 20)
            if not part:
                raise RuntimeError("the MCP server closed its output")
            buffer += part
            *lines, buffer = buffer.split(b"\n")
            for line in filter(None, lines):
                answer = json.loads(line)
                if answer.get("id") == last:
                    if "error" in answer:
                        raise RuntimeError(json.dumps(answer["error"]))
                    return answer["result"]
        return None

    try:
        call("initialize", {"protocolVersion": "2025-03-26", "capabilities": {},
                            "clientInfo": {"name": "agent-retrieval-bench", "version": "1"}})
        call("notifications/initialized", {}, reply=False)
        yield call
    finally:
        process.stdin.close()
        try:
            process.wait(5)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def peak_rss(pid):
    with contextlib.suppress(OSError):
        for line in Path(f"/proc/{pid}/status").read_text().splitlines():
            if line.startswith("VmHWM:"):
                return int(line.split()[1]) * 1024
    return None


def search(call, mode, query, limit):
    arguments = {"query": query, "limit": limit}
    if mode == "files":
        arguments["files"] = True
    started = time.monotonic()
    result = call("tools/call", {"name": "code_search", "arguments": arguments})
    seconds = time.monotonic() - started
    text = result["content"][0]["text"]
    if result.get("isError"):
        raise RuntimeError(text)
    hits = (FILE_HIT if mode == "files" else SYMBOL_HIT).findall(text)
    count = re.match(r"(\d+) (?:matching file|hit)", text)
    if (int(count[1]) if count else 0) != len(hits):
        raise RuntimeError(f"read {len(hits)} hits from: {text[:120]}")
    return text, hits, seconds


def run_snapshot(args, corpus, samples, log):
    rows, build = [], {"repo": samples[0]["repo"], "base_commit": samples[0]["base_commit"],
                       "corpus": corpus.parts[-3], "samples": len(samples)}
    with tempfile.TemporaryDirectory(prefix="arb-") as temporary:
        base = Path(temporary)
        # A neutral name: the folder's name must not add words to the search.
        folder = base / "checkout"
        folder.mkdir()
        paths = write_snapshot(folder, corpus)
        build["files"] = len(paths)
        (base / "gateway").mkdir()
        with gateway(args.server, base / "gateway", log) as (address, env, pid), \
                mcp(args.client, address, env, folder, log) as call:
            # Uploads and indexes the snapshot, so that the samples measure the query alone.
            # Its answer is not used.
            build["build_seconds"] = round(search(call, args.mode, "readme", 1)[2], 4)
            for sample in samples:
                row = {k: sample[k] for k in ("sample_id", "task", "repo", "base_commit")}
                try:
                    text, hits, seconds = search(call, args.mode, sample["query"], args.limit)
                    ranked = list(dict.fromkeys(h for h in hits if h in paths))
                    row.update(status="ok", ranked_files=ranked, raw_hits=len(hits),
                               outside_corpus=len({h for h in hits if h not in paths}),
                               seconds=round(seconds, 4), response=text)
                except (RuntimeError, TimeoutError) as error:
                    row.update(status="error", ranked_files=[], error=str(error)[:500])
                rows.append(row)
            build["gateway_peak_rss_bytes"] = peak_rss(pid)
    return rows, build


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", type=Path, required=True, help="holds benchmark/ and corpus/")
    parser.add_argument("--client", default=shutil.which("prod-code"))
    parser.add_argument("--server", default=shutil.which("prod-code-server"))
    parser.add_argument("--mode", choices=["files", "symbols"], default="files")
    parser.add_argument("--limit", type=int, default=100)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    args.out.mkdir(parents=True)
    groups = cases(args.data)
    version = subprocess.run([args.client, "--version"], capture_output=True, text=True,
                             check=True).stdout.strip()
    print(version, args.mode, sum(map(len, groups.values())), "samples,", len(groups), "corpora")
    with open(args.out / "predictions.jsonl", "w", encoding="utf-8") as predictions, \
            open(args.out / "snapshots.jsonl", "w", encoding="utf-8") as snapshots, \
            open(args.out / "server.log", "wb") as log:
        for number, (corpus, samples) in enumerate(groups.items(), 1):
            try:
                rows, build = run_snapshot(args, corpus, samples, log)
            except (RuntimeError, TimeoutError, OSError, subprocess.SubprocessError) as error:
                build = {"corpus": str(corpus.relative_to(args.data)), "error": str(error)[:500]}
                rows = [{**{k: s[k] for k in ("sample_id", "task", "repo", "base_commit")},
                         "status": "error", "ranked_files": [], "error": str(error)[:500]}
                        for s in samples]
            for row in rows:
                predictions.write(json.dumps(row, ensure_ascii=False) + "\n")
            snapshots.write(json.dumps(build) + "\n")
            predictions.flush()
            failed = sum(r["status"] == "error" for r in rows)
            print(f"{number}/{len(groups)} {samples[0]['repo']} {build.get('files')} files, "
                  f"{len(rows)} samples, {failed} failed", flush=True)


if __name__ == "__main__":
    main()
