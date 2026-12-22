# prod-code on Agent Retrieval Bench

[Agent Retrieval Bench](https://github.com/eyuansu62/agent-retrieval-bench) (ARB) asks a tool to name the files a coding agent needs next. These are static results of prod-code v0.6.1 on all 345 positive samples, scored with ARB's evaluator.

| `code_search` mode | Recall@5 | Recall@10 | Recall@20 | MRR | BCY@8k |
| --- | ---: | ---: | ---: | ---: | ---: |
| Files (`files: true`) | 0.5501 | 0.6572 | 0.7694 | 0.4928 | 0.5728 |
| Declarations (default), reduced to files | 0.1775 | 0.2609 | 0.3821 | 0.1471 | 0.2143 |

File mode per task:

| Task | n | Recall@5 | Recall@20 | MRR | BCY@8k |
| --- | ---: | ---: | ---: | ---: | ---: |
| trace2code | 101 | 0.7640 | 0.9422 | 0.6710 | 0.7541 |
| comment2context | 80 | 0.3000 | 0.5854 | 0.2882 | 0.3146 |
| code2test | 106 | 0.6009 | 0.7981 | 0.5028 | 0.6528 |
| edit2ripple | 58 | 0.4296 | 0.6695 | 0.4464 | 0.4670 |

## What to keep in mind

- **The file ranking was developed on these samples.** Its rules and weights were chosen while looking at scores on all 345, so there is no held-out half. Expect lower scores on other repositories.
- Gin supplies 88 of the 345 samples. Without it, Recall@20 is 0.7073 and MRR is 0.3874.
- The 82 samples whose right answer is no file were not run.

## Method

- **Source:** the released corpus. Each snapshot is written from its `kind=file` rows into a Git checkout without commits. No history, network, language server, embedding model or GPU is used.
- **Query:** the sample's `query` object as JSON with sorted keys, the text ARB's `query_text_for_eval` returns, without truncation.
- **Calls:** one `code_search` call per sample with a limit of 100. A separate call with the query `readme` uploads and indexes each snapshot first. Its answer is not used.
- **Ranking:** file mode returns files. In declaration mode a file keeps the rank of its first declaration. The file named in a `comment2context` query stays in the ranking.
- **Depth:** 94 to 100 files per sample in file mode, 18 to 95 in declaration mode. MRR sees only these.
- **Failures:** none.

## Cost

Measured on Linux x86_64 with an AMD Ryzen 9 7950X3D, one sample at a time, in file mode. There are 218 distinct snapshots. The run builds 294 indexes, because it treats each task's corpus separately.

| Quantity | Median | 95th percentile | Maximum |
| --- | ---: | ---: | ---: |
| Upload and index a snapshot | 0.34 s | 4.22 s | 7.00 s |
| Query, through MCP | 0.09 s | 0.54 s | 1.75 s |

The index is in memory. Peak memory of the gateway was 46 MiB at the median and 347 MiB at most. No model is called.

A second run gave the same ranking for every sample.

## Versions

| Item | Value |
| --- | --- |
| prod-code | release [v0.6.1](https://github.com/alex09x/prod-code/releases/tag/v0.6.1), `x86_64-unknown-linux-gnu` client and server |
| Evaluator | `eyuansu62/agent-retrieval-bench` at `9e4d68937f29d5967afd62f4f6a24c1478298133` |
| Dataset | `eyuansu71/agent_retrieval_bench` at `5901e1ee3aff048290db72edf9c63bc498b79ea3`, four v2 positive subsets |

```
712b2699d3f963c2f940688ae5248304263c4ecda1b3831b2801c95712a50b85  v2_code2test/samples.jsonl
543267024f7f06127c50664a3a1b8825d3c213e4b12dbbfabf9a3346902ad796  v2_comment2context/samples.jsonl
9d0ff50155fa4f65c1bbb632abc4f1f11393c50fa7b0a9249e06128b368b6266  v2_trace2code/samples.jsonl
31d97ffe815dda8730149880c0159239a986eceb306e5a5df816dfc420717cef  v2_edit2ripple/samples.jsonl
```

## Rescore without running prod-code

`DATA` holds the unpacked `benchmark/` and `corpus/` directories of the four releases, and `ARB` is a checkout of the benchmark.

```sh
shasum -a 256 -c SHA256SUMS
python3 rescore.py --data DATA --evaluator ARB --predictions results/files-0.6.1.jsonl.gz
python3 rescore.py --data DATA --evaluator ARB --predictions results/symbols-0.6.1.jsonl.gz
```

The `.jsonl.gz` files hold, per sample, the ranked files and the full text of the tool's answer. The excerpts in the answers come from the benchmark's repositories and keep their licenses.

## Run it again

On Linux, with `prod-code` and `prod-code-server` 0.6.1 on `PATH`:

```sh
python3 run.py --data DATA --out files
python3 run.py --data DATA --mode symbols --out symbols
```
