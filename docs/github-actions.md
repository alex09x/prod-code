# Hosted CI and native releases

GitHub Actions uses standard hosted runners. No job connects to the development
cluster. Signing credentials belong only to the protected `release-signing`
environment; PR jobs have a read-only token and no signing credentials.

## Pull requests and main

To stage a release before tagging, run **Native release** from main with
the tag field set to `main` and publication unchecked. This builds the
checked-out main commit and derives the version from its Cargo manifest.
Check all native jobs and the generated notes before tagging that same
commit. Publication still requires a version tag and green push CI.

`CI` runs on pull requests, pushes to main and manual dispatch. It checks Rust
formatting, runs workspace Clippy and existing Rust unit, binary, integration and
documentation tests. The integration targets are split into bounded shards to
fit standard runner disks. Each target runs once; existing ignored/live tests
remain ignored and are visible in Cargo's summaries. This does not claim GUI,
LAN or opt-in real-language-server acceptance.

An owner-authored PR from this repository can supply the checks for its merge
to main. The owner must also merge it. The push checks the PR number, head
commit and the Git tree recorded by the successful PR workflow. If they match,
the final `ci` job links to that run and the test matrix stays skipped.
Release publication still requires successful push CI on the exact main commit.
Direct pushes, forks, other authors, changed trees and missing evidence use
the normal workflow.

### Diagnosing a stalled analyzer test

For #2183, the last line of [the failed run](https://github.com/alex09x/prod-code/actions/runs/48988176924)
reported seven tests starting. The runner shut down 237 seconds later. That
log alone cannot identify the cause. The test harness in [#2185](https://github.com/alex09x/prod-code/pull/2185)
limits startup and individual requests so a silent child reports the phase or
method that stalled. To exercise only this binary on a Linux node with
`ridx` and the matching `ridx-driver` on PATH, run

```sh
mitts test --locked -p prod-code-mcp --test introduce_variable_preservation
```

Check for the seven original cases and the five harness tests. All twelve
reported PASS in [shard 24 on main](https://github.com/alex09x/prod-code/actions/runs/49055188709/job/150893657978).
Use the binary name when checking a newer run because shard numbers change.

### Test prerequisites

Runtime shards provision ridx and ridx-driver, gopls, the TypeScript server,
basedpyright, Ruff, clangd, ripgrep, sccache, rustfmt, Clippy and
standard-library sources. A missing required tool is
an error, not a skipped passing test. Each shard continues after a failed target
and reports all its failed targets at the end.
The overlay lifecycle tests also require unprivileged user namespaces. Their
Ubuntu24.04 restriction is disabled only in disposable, unprivileged CI VMs;
the provisioning script refuses local or self-hosted execution. No signing
secret is present in those jobs, and no setting is changed on a production node.

Clippy warnings are reported without `-D warnings`: the repository has existing
warnings and this migration does not conceal them or call strict lint clean.
The final `ci` job requires every planned job to succeed. Source changes still
follow the development validation policy; hosted checks run on the complete PR.

A separate standard macOS ARM64 job runs the client update/package trust tests.
It verifies the checksums and Developer ID team of one current public release
and installs it only as a disposable test fixture. Required negative tests must
execute and pass; an empty test filter cannot satisfy the job. This job has no
signing/notarization secrets and does not sign a release.

The [Mitts action](https://github.com/alex09x/mitts/blob/main/docs/github-action.md)
installs Mitts and restores its store. There is one cache entry per OS and
architecture, `mitts-Linux-X64-*` and `mitts-macOS-ARM64-*`. The `Caches`
workflow (`cache.yml`) is its only writer. It runs on main when a manifest, the lockfile
or a Cargo setting changes, builds what the lint job, the test shards and the macOS
job need, saves the store and deletes the entry it replaces. The store holds
dependencies only, so every job still compiles the workspace crates it uses. CI jobs
only restore, and a pull request adds no entry. The writer is a separate
workflow because CI skips its jobs on main after a reused pull request. Its toolchain,
`CARGO_*` settings and runner images must equal those of `ci.yml`.
`scripts/ci/test_mitts_cache.py` checks that. Release builds restore nothing: they run
on Ubuntu 22.04, and the Linux entry holds C objects compiled on 24.04. `target/`
directories are never uploaded.

The same workflow writes the other three entries: the Go language server, the Node,
Python and sccache tools, and the Rust Intelligence pair. No workflow uses
`actions/cache`, which also saves, and a test checks that. The `warm` job passes the
Rust Intelligence pair to the shards as an artifact kept for one day. It takes the pair
from the cache, or builds it when a pull request changes its version.
Pull requests scope test shards to affected workspace crates and their reverse
dependents (including runtime binary consumers), documentation-only edits skip
compilation jobs, and verified workspace-only version bumps run a fast locked
metadata and `build_fingerprint` smoke gate; pushes to `main` and manual
dispatches always run the full workspace suite so every tagged release commit
has complete verification. Test debug
information and incremental compilation are disabled on hosted runners to bound
disk usage. Runtime Linux shards and the cache workflow override development/test
optimization to level 1 in their disposable Cargo configuration, including analyzer
dependencies and source-built gateway children, keeping Mitts `ActionKey`s identical.
Interactive query deadlines remain unchanged.
The gateway `live` target runs its process-heavy fixtures sequentially to bound
memory on the standard VM; concurrency exercised inside each fixture is retained.
No paid larger runner is selected. Release artifacts expire after
one day; GitHub's account-level storage allowances still apply.

## Release credentials

Configure an environment named `release-signing`, limited to main and release
tags, with the repository owner as a required reviewer. Restrict who can edit
and approve privileged workflow code. Environment Secrets are:

| Name | Value |
| --- | --- |
| `APPLE_CERTIFICATE_P12_BASE64` | Base64 of only the Developer ID Application identity, exported as encrypted PKCS#12 |
| `APPLE_CERTIFICATE_PASSWORD` | Random PKCS#12 wrapping password |
| `APPLE_SIGNING_IDENTITY` | Developer ID Application identity name or certificate fingerprint |
| `APPLE_NOTARY_KEY_P8` | Managed App Store Connect API private key permitted to notarize |
| `APPLE_NOTARY_KEY_ID` | API key identifier |
| `APPLE_NOTARY_ISSUER_ID` | Team issuer identifier |

Secret values never belong in a workflow, issue, artifact or command log. Import
only the required identity into an ephemeral Keychain on a separate signing VM.
Native source/build scripts run in unprivileged jobs before the signing job,
without access to this environment. Temporary certificate/key files and the
Keychain are removed on exit; GitHub destroys the hosted VM after the job.
Secret storage is not a defense against malicious privileged workflow code.

## Tag releases and dry runs

After the version/changelog PR is merged and `CI` is green for that exact main
commit, push its annotated `vMAJOR.MINOR.PATCH` tag. `Native release` validates
the tag version and main ancestry, requires successful main CI, and builds both
client and gateway natively on Linux x86_64, Linux ARM64 and macOS ARM64. Linux
builds use Ubuntu22.04 and the existing GLIBC2.35 gate.

The signing job requires environment approval. It signs both Mac executables
with Developer ID, hardened runtime and a secure timestamp. Apple notarization
must return `Accepted`; missing secrets, failed signing or notarization stop
the release. There is no unsigned/ad-hoc fallback. Raw CLI executables receive
online notarization tickets; tickets cannot be stapled to standalone binaries.
This workflow does not promise offline Gatekeeper checking or generate a DMG/PKG.

The collector accepts only the six expected binaries, checks their notarization
receipt and hashes, generates `SHA256SUMS`, creates a draft and verifies all seven
downloaded assets before publication. Existing releases are never overwritten.
Only the nine newest stable release objects are retained; Git tags are preserved.
No cluster deployment or restart is performed.

To test without publication:

```sh
gh workflow run release.yml --ref main -f tag=v0.3.51 -F publish=false
```

Manual dispatch is allowed only from main. A dry run may use a historical tag,
does not require a historical hosted CI result and never changes its release.
The three platform artifact archives, signing receipt and checksum artifact
remain available for one day. An accepted notarization or a green workflow must
be observed in the real run before claiming the pipeline is operational.
