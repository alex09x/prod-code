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

## Homebrew

On Apple Silicon or Linux x86-64 and ARM64, install both executables with
one formula. Homebrew does not start a gateway or register any workers.

```sh
brew install alex09x/apps/prod-code
brew test alex09x/apps/prod-code
prod-code --version
prod-code-server --version
```

If you already installed the client another way, check `command -v prod-code`.
Use `"$(brew --prefix prod-code)/bin/prod-code"` to select the Homebrew copy.
To remove only the formula, use `brew uninstall alex09x/apps/prod-code`
after stopping services that depend on it.

## Installer

For a single role, download the installer into an empty directory and
inspect it before running it. This example pins the client to v0.4.0.
On a build host use `sh install.sh server` with the same version.

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
VERSION=v0.4.0 sh install.sh client
export PATH="$HOME/.local/bin:$PATH"
prod-code --version
```

## Check a download by hand

On each machine, open the same [release](https://github.com/alex09x/prod-code/releases/latest).
Download `SHA256SUMS` and the file for that machine from the table above.
Use an empty directory. You can use a browser or the commands below.

Set `binary=prod-code` on the laptop or `binary=prod-code-server` on the build
machine. The example uses v0.4.0. When choosing a newer release, change
`tag` on both machines. The commands run in a subshell so a failed check
stops the installation without closing your terminal.

```sh
binary=prod-code
tag=v0.4.0
(
  set -eu
  case "$binary" in prod-code|prod-code-server) ;; *) exit 1 ;; esac
  case "$(uname -s)-$(uname -m)" in
    Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
    Linux-aarch64|Linux-arm64) target=aarch64-unknown-linux-gnu ;;
    Darwin-arm64) target=aarch64-apple-darwin ;;
    *) echo 'Unsupported platform' >&2; exit 1 ;;
  esac
  file="$binary-$target"
  base="https://github.com/alex09x/prod-code/releases/download/$tag"
  curl -fsSLo "$file" "$base/$file"
  curl -fsSLo SHA256SUMS "$base/SHA256SUMS"
  expected=$(awk -v name="$file" 'NF == 2 && $2 == name {print $1}' SHA256SUMS)
  if [ "$target" = aarch64-apple-darwin ]; then
    actual=$(shasum -a 256 < "$file")
    codesign --verify --strict -R '=anchor apple generic and certificate leaf[subject.OU] = "284V2M3LN9" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists' "$file"
  else
    actual=$(sha256sum < "$file")
  fi
  [ "${actual%% *}" = "$expected" ] || { echo 'Checksum mismatch' >&2; exit 1; }
  chmod 755 "$file"
  banner=$("./$file" --version)
  [ "$(printf '%s\n' "$banner" | tail -n 1)" = "$binary ${tag#v}" ] || exit 1
  mkdir -p "$HOME/.local/bin"
  install -m 755 "$file" "$HOME/.local/bin/$binary"
)
export PATH="$HOME/.local/bin:$PATH"
```

If you downloaded both files in a browser, omit the two curl commands.
The [installer](../scripts/packaging/install.sh) performs these checks automatically.
It accepts `client` (the default) or `server`. Set `VERSION` to an available
release tag to pin both machines. Set `PROD_CODE_INSTALL_DIR` to override
`$HOME/.local/bin`. It needs curl and either sha256sum or shasum.

## Connect the two machines

Install the compiler and language server on the build machine. The [Go example](../README.md#install)
needs Go 1.22+ and gopls. For Rust, see [the toolchain guide](build-node-toolchains.md).
Keep port 9400 on loopback. Trusted clients can upload source and run
commands as the gateway user. Choose a writable storage directory with room
for project copies and build outputs.

On the build machine, leave this process running in the foreground.

```sh
prod-code-server --version
prod-code-server --bind 127.0.0.1:9400 --storage "$HOME/prod-code-workspaces"
```

On the laptop, substitute your SSH alias for `build-box` and leave the tunnel open.

```sh
ssh -NT -o ExitOnForwardFailure=yes -L 127.0.0.1:19400:127.0.0.1:9400 build-box
```

In a second terminal, check the versions and the forwarded gateway.

```sh
prod-code --version
export PROD_CODE_REMOTE=127.0.0.1:19400
export PROD_CODE_PIN_NODE=remote
prod-code status --remote "$PROD_CODE_REMOTE" --pin-node remote
```

Expect a healthy status from your chosen endpoint. Check the address, firewall
and running gateway if the connection fails. In an existing cluster, keep
`--remote "$PROD_CODE_REMOTE" --pin-node remote` on test and build commands
to prevent placement on a different machine. Stop the foreground gateway with
Ctrl-C after the trial.

## Updates

For a standalone client, `prod-code update --check` checks for a release.
`prod-code update` updates only that executable. For Homebrew use
`brew update` and `brew upgrade alex09x/apps/prod-code` on each host with
the formula. Both files change together. Neither method restarts services.

For a fleet, follow [the staged upgrade and rollback procedure](workers.md#upgrade-or-roll-back).
Keep the previous executable paths and service definitions. A running gateway
can report the old version even when a new file is on disk. Check the live PID
and version, restart editor sessions and verify [MCP tools](mcp-catalog-refresh.md).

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

## Updating the Homebrew tap

After the three platform checks pass, the release workflow verifies all six
downloads and saves `prod-code.rb` in the `homebrew-formula` artifact. It opens
a pull request in `alex09x/homebrew-apps` for the latest stable release.
Review the formula and check both executable versions before merging.

Set the Actions secret `HOMEBREW_TAP_TOKEN` in the release repository with
read and write access to Contents and Pull requests on the tap only.
If the tap step fails, the release and formula artifact remain available.
Rerun the failed job to reuse the version branch and pull request.
