#!/usr/bin/env python3
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Collect only expected native assets; verify transport before optional publication."""

import hashlib
import json
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
from pathlib import Path

TRIPLETS = [
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "aarch64-apple-darwin",
]
EXPECTED = {
    f"{binary}-{triplet}"
    for triplet in TRIPLETS
    for binary in ["prod-code", "prod-code-server"]
}


def digest(path):
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(block)
    return result.hexdigest()


def collect(incoming, output):
    output.mkdir()
    receipt = None
    seen = set()
    for archive_path in sorted(incoming.glob("*/*.tar")):
        with tarfile.open(archive_path) as archive:
            for member in archive.getmembers():
                if member.isdir() and member.name in [".", "./"]:
                    continue
                name = member.name.removeprefix("./")
                if (
                    not member.isfile()
                    or name not in EXPECTED | {"notarization.json"}
                    or name in seen
                    or member.size > 256 * 1024 * 1024
                ):
                    raise ValueError(
                        "unexpected, duplicate or unsafe release archive member"
                    )
                seen.add(name)
                with (
                    archive.extractfile(member) as source,
                    (output / name).open("wb") as dest,
                ):
                    shutil.copyfileobj(source, dest)
                if name == "notarization.json":
                    receipt = json.loads((output / name).read_text())
    if seen != EXPECTED | {"notarization.json"}:
        raise ValueError("missing native release assets or notarization receipt")
    if receipt.get("status") != "Accepted":
        raise ValueError("notarization was not accepted")
    mac = {n for n in EXPECTED if n.endswith("apple-darwin")}
    if set(receipt.get("sha256", {})) != mac:
        raise ValueError("notarization receipt does not cover exactly both Mac assets")
    for name in mac:
        if digest(output / name) != receipt["sha256"][name]:
            raise ValueError("signed Mac artifact differs from notarized bytes")
    (output / "notarization.json").unlink()
    manifest = "".join(
        f"{digest(output / name)}  {name}\n" for name in sorted(EXPECTED)
    )
    (output / "SHA256SUMS").write_text(manifest)
    return manifest


def gh(*args):
    return subprocess.check_output(["gh", *args], text=True).strip()


def release_notes(tag, changelog):
    """Select a single release, preserving its Markdown and pinning guide links."""
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError("invalid release tag")
    sections = re.split(r"^##[ \t]+", changelog, flags=re.MULTILINE)[1:]
    matches = [s.partition("\n")[2].strip() for s in sections
               if s.split(maxsplit=1)[:1] == [tag]]
    if len(matches) != 1:
        raise ValueError(f"expected one CHANGELOG.md section for {tag}")
    body = re.sub(r"<!--.*?-->", "", matches[0], flags=re.DOTALL).strip()
    if not any(line.strip() and not line.lstrip().startswith("#") for line in body.splitlines()):
        raise ValueError(f"empty release notes for {tag}")
    base = f"https://github.com/alex09x/prod-code/blob/{tag}/"
    body = re.sub(r"\]\((?![a-zA-Z][\w+.-]*:|/|#)([^)\s]+)\)",
                  lambda m: f"]({base}{m[1]})", body)
    return (body + "\n\n### Downloads\n\n"
            "Verify the client and gateway binaries with `SHA256SUMS`. "
            "The macOS binaries are signed with Developer ID and notarized by Apple.")


def verify_notes(tag, expected):
    actual = json.loads(gh("release", "view", tag, "--json", "body"))["body"]
    if not actual or actual.replace("\r\n", "\n").strip() != expected.strip():
        raise ValueError(f"GitHub release notes differ from the changelog for {tag}")


def publish(tag, output, notes):
    existing = json.loads(
        gh("release", "list", "--limit", "100", "--json", "tagName,isDraft")
    )
    if any(r["tagName"] == tag for r in existing):
        raise ValueError(
            "release already exists; published bytes are never overwritten"
        )
    version = tuple(map(int, tag[1:].split(".")))
    stable = [
        r
        for r in existing
        if not r["isDraft"] and re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", r["tagName"])
    ]
    if any(tuple(map(int, r["tagName"][1:].split("."))) >= version for r in stable):
        raise ValueError(
            "release version must be newer than the published stable versions"
        )
    gh(
        "release",
        "create",
        tag,
        "--verify-tag",
        "--draft",
        "--title",
        tag,
        "--notes",
        notes,
        *[str(output / name) for name in sorted(EXPECTED | {"SHA256SUMS"})],
    )
    verify_notes(tag, notes)
    with tempfile.TemporaryDirectory() as directory:
        gh("release", "download", tag, "--dir", directory)
        downloaded = Path(directory)
        if {p.name for p in downloaded.iterdir()} != EXPECTED | {"SHA256SUMS"}:
            raise ValueError("downloaded release asset set differs")
        for name in EXPECTED | {"SHA256SUMS"}:
            if digest(downloaded / name) != digest(output / name):
                raise ValueError(
                    "downloaded draft asset digest differs; draft retained"
                )
    gh("release", "edit", tag, "--draft=false", "--latest")
    verify_notes(tag, notes)
    retained = sorted(
        [tag] + [r["tagName"] for r in stable],
        key=lambda item: tuple(map(int, item[1:].split("."))),
        reverse=True,
    )
    for old in retained[9:]:
        before = gh("api", f"repos/{os.environ['GH_REPO']}/git/ref/tags/{old}")
        gh("release", "delete", old, "--yes")
        after = gh("api", f"repos/{os.environ['GH_REPO']}/git/ref/tags/{old}")
        if json.loads(before)["object"] != json.loads(after)["object"]:
            raise ValueError("release retention unexpectedly altered a Git tag")


if __name__ == "__main__":
    tag = os.environ["RELEASE_TAG"]
    commit = os.environ["RELEASE_COMMIT"]
    if not re.fullmatch("[0-9a-f]{40}", commit):
        raise ValueError("expected the release plan's commit")
    changes = subprocess.check_output(["git", "show", f"{commit}:CHANGELOG.md"], text=True)
    notes = release_notes(tag, changes)
    root = Path(os.environ["RUNNER_TEMP"])
    out = root / "release"
    manifest = collect(root / "incoming", out)
    subprocess.run(["python3", "scripts/ci/check_guide.py", str(out)], check=True)
    print(manifest)
    if os.environ.get("PUBLISH_RELEASE") == "true":
        publish(tag, out, notes)
    else:
        print(notes)
        print("Dry run: no GitHub release created or changed")
