#!/usr/bin/env python3
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Score saved rankings with the evaluator of Agent Retrieval Bench. Runs no retrieval."""
import argparse
import gzip
import hashlib
import json
import statistics
import sys
from pathlib import Path

METRICS = ["Recall@5", "Recall@10", "Recall@20", "MRR"]


def score(args):
    sys.path.insert(0, str(args.evaluator / "src"))
    from agent_retrieval_bench import baseline, bcy_curve

    opened = gzip.open if args.predictions.suffix == ".gz" else open
    with opened(args.predictions, "rt", encoding="utf-8") as lines:
        predictions = {row["sample_id"]: row for row in map(json.loads, lines)}
    groups = {}
    for path in sorted(args.data.glob("benchmark/v2_*/samples.jsonl")):
        with open(path, encoding="utf-8") as lines:
            for sample in map(json.loads, lines):
                corpus = (args.data / "corpus" / path.parent.name
                          / sample["repo"].replace("/", "__")
                          / f"{sample['base_commit']}.chunks.jsonl")
                groups.setdefault(corpus, []).append((path.parent.name[3:], sample))
    known = {sample["id"] for samples in groups.values() for _, sample in samples}
    if set(predictions) - known:
        raise SystemExit("predictions name samples that are not in the data")
    rows = []
    for corpus, samples in groups.items():
        with open(corpus, encoding="utf-8") as lines:
            files = {row["path"]: row for row in map(json.loads, lines) if row["kind"] == "file"}
        repo, commit = samples[0][1]["repo"], samples[0][1]["base_commit"]
        cache = bcy_curve.CorpusFileCache({(repo, commit): corpus})
        for task, sample in samples:
            row = predictions.get(sample["id"], {"status": "error", "ranked_files": []})
            ranked = list(dict.fromkeys(row["ranked_files"])) if row["status"] == "ok" else []
            gold = baseline.target_gold_files(sample)
            found = baseline.sample_metrics(gold, [files[path] for path in ranked])
            metrics = {name: found[name] for name in METRICS}
            for budget in bcy_curve.DEFAULT_BUDGETS:
                packed = bcy_curve.pack_files(repo, commit, ranked[:20], set(gold), cache, budget)
                metrics[f"BCY@{budget // 1000}k"] = packed["bcy"]
            # The split of the other community results.
            even = hashlib.sha256(sample["id"].encode()).digest()[0] % 2 == 0
            rows.append({"sample_id": sample["id"], "task": task, "repo": repo,
                         "split": "dev" if even else "heldout", "status": row["status"],
                         "metrics": metrics})
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data", type=Path, required=True, help="holds benchmark/ and corpus/")
    parser.add_argument("--evaluator", type=Path, required=True, help="agent-retrieval-bench")
    parser.add_argument("--predictions", type=Path, required=True)
    parser.add_argument("--out", type=Path, help="write the per-sample scores here")
    args = parser.parse_args()
    rows = score(args)
    names = list(rows[0]["metrics"])
    print("| Samples | n |", " | ".join(names), "|")
    print("| --- | ---: |", " | ".join("---:" for _ in names), "|")

    def show(label, chosen):
        means = [statistics.mean(row["metrics"][name] for row in chosen) for name in names]
        print(f"| {label} | {len(chosen)} |", " | ".join(f"{mean:.4f}" for mean in means), "|")

    show("all", rows)
    for key in ("task", "split"):
        for value in sorted({row[key] for row in rows}):
            show(value, [row for row in rows if row[key] == value])
    show("without gin-gonic/gin", [row for row in rows if row["repo"] != "gin-gonic/gin"])
    failed = [row["sample_id"] for row in rows if row["status"] != "ok"]
    if failed:
        show("answered", [row for row in rows if row["status"] == "ok"])
    print(f"\nfailed: {len(failed)}", *failed)
    if args.out:
        args.out.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")


if __name__ == "__main__":
    main()
