#!/usr/bin/env python3
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Reuse only a verified merge tree from an owner-authored PR."""

import json
import os
import re
import subprocess
import time


def eligible_run(get, repo, sha, before):
    owner = repo.split("/")[0]
    commit = get(f"commits/{sha}")
    parents = [p["sha"] for p in commit["parents"]]
    if not parents or parents[0] != before:
        return None
    tree = commit["commit"]["tree"]["sha"]
    pulls = get(f"commits/{sha}/pulls")
    if len(pulls) != 1:
        return None
    number = pulls[0]["number"]
    pr = get(f"pulls/{number}")
    if not (pr["merged"] and pr["merge_commit_sha"] == sha
            and pr["user"]["login"] == pr["merged_by"]["login"] == owner
            and pr["base"]["ref"] == "main"
            and pr["head"]["repo"]["full_name"] == pr["base"]["repo"]["full_name"] == repo):
        return None
    head = pr["head"]["sha"]
    if not re.fullmatch("[0-9a-f]{40}", head):
        return None
    runs = get(f"actions/workflows/ci.yml/runs?event=pull_request&head_sha={head}")
    # Only the latest run counts. The branch may already have been deleted.
    run = next(iter(runs["workflow_runs"]), None)
    if not (run and run["event"] == "pull_request" and run["head_sha"] == head
            and run["head_repository"]["full_name"] == repo
            and run["path"] == ".github/workflows/ci.yml"
            and run["conclusion"] == "success"):
        return None
    jobs = get(f"actions/runs/{run['id']}/jobs?per_page=100")
    for job in jobs["jobs"]:
        if job["name"] == "ci" and job["conclusion"] == "success" and any(
            step["name"] == f"Verified PR {number} tree {tree}"
            and step["conclusion"] == "success" for step in job["steps"]
        ):
            return int(run["id"])
    return None


def main():
    repo = os.environ["GITHUB_REPOSITORY"]
    deadline = time.monotonic() + 45

    def get(endpoint):
        return json.loads(subprocess.check_output(
            ["gh", "api", f"repos/{repo}/{endpoint}"],
            timeout=max(0.1, deadline - time.monotonic()),
        ))

    try:
        run = eligible_run(get, repo, os.environ["GITHUB_SHA"], os.environ["BEFORE"])
    except (KeyError, TypeError, ValueError, OSError, subprocess.SubprocessError) as exc:
        print(f"Cannot verify PR checks ({type(exc).__name__}). Running normal CI.")
        return
    if run:
        print(f"Reusing https://github.com/{repo}/actions/runs/{run}")
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as output:
            print(f"run_id={run}", file=output)
    else:
        print("No matching owner PR with verified results. Running normal CI.")


if __name__ == "__main__":
    main()
