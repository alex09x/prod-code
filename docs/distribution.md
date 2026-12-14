# Installing native releases

Start with the [two-machine example](../README.md#install). The
[release page](https://github.com/alex09x/prod-code/releases/latest) has six executables
and one checksum file. Each row lists the files for a single host. The client and
server can run on different architectures.

| Host | Client | Gateway |
| --- | --- | --- |
| Linux x86-64 | `prod-code-x86_64-unknown-linux-gnu` | `prod-code-server-x86_64-unknown-linux-gnu` |
| Linux ARM64 | `prod-code-aarch64-unknown-linux-gnu` | `prod-code-server-aarch64-unknown-linux-gnu` |
| macOS Apple Silicon | `prod-code-aarch64-apple-darwin` | `prod-code-server-aarch64-apple-darwin` |

Linux requires glibc 2.35 or newer. Intel Macs, musl and Windows have no native
download. The packaging scripts are for local builds. GitHub releases ship raw
binaries, without system packages, disk images or service units.

## Check a download by hand

Choose a release tag and download the file for your role and its `SHA256SUMS`
from that same release. For example, on Linux x86-64, in an empty directory:

```sh
base=https://github.com/alex09x/prod-code/releases/latest/download
file=prod-code-x86_64-unknown-linux-gnu
curl -fLO "$base/$file"
curl -fLO "$base/SHA256SUMS"
awk -v file="$file" '$2 == file {print}' SHA256SUMS | sha256sum -c - &&
  install -Dm755 "$file" "$HOME/.local/bin/prod-code"
```

On macOS use `shasum -a 256` and verify the Developer ID signature.
The [installer](../scripts/packaging/install.sh) checks both automatically on macOS.
It accepts `client` (the default) or `server`. Set `VERSION` to an available
release tag to pin both machines. Set `PROD_CODE_INSTALL_DIR` to override
`$HOME/.local/bin`. It needs curl and either sha256sum or shasum.

## Updates

Run `prod-code update --check` to check the client, then `prod-code update`.
For the gateway, stop new work, let active sessions finish, install the matching
server and restart it with the same storage and bind options. Check both version
banners and run `prod-code status` from the client. Restart editor sessions
and check [MCP tool discovery](mcp-catalog-refresh.md) after an upgrade.

## Release checks

Before tagging, add one `## vX.Y.Z` section to [CHANGELOG.md](../CHANGELOG.md)
with the fixes, behavior changes and any upgrade steps. The release workflow
reads that section from the tagged commit. It rejects a missing, empty or
duplicate section. A dry run prints the notes. Publication checks the draft
and public text against the generated notes and keeps the download instructions.

[Native builds](../scripts/ci/build-native.sh) check the version and architecture.
The [glibc gate](../scripts/packaging/glibc_compat.py) inspects ELF version needs,
including weak references. A missing or unreadable version table cannot prove
compatibility. The [release workflow](../.github/workflows/release.yml) signs
and notarizes macOS files. The [publisher](../scripts/ci/publish.py) checks
the exact asset set and downloads the draft again to compare digests.
Only the nine most recent stable releases retain their downloads. Use the latest
link for new installations. A Git tag alone does not guarantee binary availability.

For editor configuration see [Zed](../editors/zed/README.md) and
[the LSP bridge](../REFERENCE.md#in-an-editor).
