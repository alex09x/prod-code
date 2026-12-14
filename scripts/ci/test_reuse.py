#!/usr/bin/env python3
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Check when a main push may reuse the owner's pull request run."""

import unittest
from copy import deepcopy

from reuse import eligible_run
from scope import verify_ci_results


class ReuseTests(unittest.TestCase):
    def setUp(self):
        self.repo = "alex09x/prod-code"
        self.sha, self.head, self.before, self.tree = (c * 40 for c in "abcd")
        self.pr = dict(number=12, merged=True, merge_commit_sha=self.sha,
                       user=dict(login="alex09x"), merged_by=dict(login="alex09x"),
                       head=dict(sha=self.head, repo=dict(full_name=self.repo)),
                       base=dict(ref="main", repo=dict(full_name=self.repo)))
        self.run = dict(id=100, head_sha=self.head, event="pull_request",
                        conclusion="success", path=".github/workflows/ci.yml",
                        head_repository=dict(full_name=self.repo))
        self.job = dict(name="ci", conclusion="success", steps=[
            dict(name=f"Verified PR 12 tree {self.tree}", conclusion="success")])
        self.data = {
            f"commits/{self.sha}": dict(parents=[dict(sha=self.before)],
                                        commit=dict(tree=dict(sha=self.tree))),
            f"commits/{self.sha}/pulls": [dict(number=12)],
            "pulls/12": self.pr,
            f"actions/workflows/ci.yml/runs?event=pull_request&head_sha={self.head}":
                dict(workflow_runs=[self.run]),
            "actions/runs/100/jobs?per_page=100": dict(jobs=[self.job]),
        }

    def check(self):
        return eligible_run(self.data.__getitem__, self.repo, self.sha, self.before)

    def test_exact_owner_merge(self):
        self.assertEqual(self.check(), 100)

    def test_identity_and_run_must_match(self):
        for obj, field, value in [
            (self.pr["user"], "login", "someone"),
            (self.pr["merged_by"], "login", "other"),
            (self.pr["head"]["repo"], "full_name", "fork/prod-code"),
            (self.pr["base"], "ref", "dev"),
            (self.pr, "merged", False),
            (self.pr, "merge_commit_sha", self.before),
            (self.run, "head_sha", self.before),
            (self.run, "event", "push"),
            (self.run, "path", ".github/workflows/another.yml"),
            (self.run, "conclusion", "failure"),
            (self.run["head_repository"], "full_name", "fork/prod-code"),
            (self.job, "conclusion", "skipped"),
            (self.job["steps"][0], "name", "Verified PR 12 tree " + self.head),
            (self.job["steps"][0], "name", "Verified PR 13 tree " + self.tree),
            (self.job["steps"][0], "conclusion", "skipped"),
        ]:
            with self.subTest(field=field, value=value):
                old = obj[field]
                obj[field] = value
                self.assertIsNone(self.check())
                obj[field] = old

    def test_no_pr_or_multiple_commits(self):
        self.assertIsNone(eligible_run(self.data.__getitem__, self.repo, self.sha, self.head))
        self.data[f"commits/{self.sha}/pulls"] = []
        self.assertIsNone(self.check())

    def test_aggregator_requires_verified_skip(self):
        needs = {key: {"result": "skipped"} for key in
                 ("plan", "lint", "warm", "test", "macos-signatures")}
        needs["reuse"] = {"result": "success", "outputs": {"run_id": "100"}}
        verify_ci_results(needs, "push")
        with self.assertRaises(AssertionError):
            verify_ci_results(needs, "pull_request")
        for key in needs:
            invalid = deepcopy(needs)
            invalid[key]["result"] = "failure"
            with self.assertRaises(AssertionError):
                verify_ci_results(invalid, "push")
        needs["reuse"]["outputs"].clear()
        with self.assertRaises(AssertionError):
            verify_ci_results(needs, "push")
