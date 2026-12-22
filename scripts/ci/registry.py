# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""The entry of a release in the official MCP registry. Reads the registry, never publishes.

registry.py manifest v1.2.3   prints the server.json to publish for that tag
registry.py check v1.2.3      compares the registry's latest entry with it; exit 1 when it differs
"""
import json
import os
import re
import subprocess as sp
import sys
import urllib.parse
import urllib.request

REGISTRY = "https://registry.modelcontextprotocol.io/v0.1/servers"
OFFICIAL = "io.modelcontextprotocol.registry/official"


def manifest(tag, text):
    """The descriptor in the repository at `tag`, with its guide pinned to that tag."""
    if not re.fullmatch(r"v\d+\.\d+\.\d+", tag):
        raise SystemExit(f"not a release tag: {tag}")
    entry = json.loads(text)
    if entry["version"] != tag[1:]:
        raise SystemExit(f"server.json at {tag} has version {entry['version']}")
    if len(entry["description"]) > 100:
        raise SystemExit("the registry takes a description of at most 100 characters")
    entry["websiteUrl"] = entry["websiteUrl"].replace("/blob/main/", f"/blob/{tag}/")
    return entry


def differences(wanted, found):
    """What the registry's entry has that is not in `wanted`, one line each."""
    if found is None:
        return [f"{wanted['name']} is not in the registry"]
    server, status = found["server"], found["_meta"][OFFICIAL]["status"]
    lines = [f"{key}: registry has {server.get(key)!r}, release has {wanted.get(key)!r}"
             for key in sorted(wanted.keys() | server.keys()) if server.get(key) != wanted.get(key)]
    if status != "active":
        lines.append(f"status: {status}")
    return lines


def latest(name):
    query = urllib.parse.urlencode({"search": name, "version": "latest"})
    request = urllib.request.Request(f"{REGISTRY}?{query}", headers={"User-Agent": "release-check"})
    with urllib.request.urlopen(request, timeout=30) as reply:
        servers = json.load(reply)["servers"]
    return next((entry for entry in servers if entry["server"]["name"] == name), None)


def main(command, tag):
    text = sp.check_output(["git", "show", f"{tag}:server.json"], text=True)
    wanted = manifest(tag, text)
    if command == "manifest":
        print(json.dumps(wanted, indent=2, ensure_ascii=False))
        return 0
    lines = differences(wanted, latest(wanted["name"]))
    report = "\n".join([f"MCP registry and {tag}: " + ("differ" if lines else "the same"), *lines])
    print(report)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8") as out:
            out.write(f"```\n{report}\n```\n")
    return 1 if lines else 0


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in ("manifest", "check"):
        raise SystemExit(__doc__)
    raise SystemExit(main(sys.argv[1], sys.argv[2]))
