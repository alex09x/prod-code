# Rust toolchains on a build node

A build node runs a project's commands with the toolchain its `rust-toolchain.toml` names.
rustup installs what is missing the first time a command needs it. This page covers the one
way that goes wrong and stays wrong until someone repairs the node.

## Rust modules outside the package directory

For modules included through `#[path]`, use Rust Intelligence with
[the external module fix](https://github.com/alex09x/rust-intelligence/pull/33).
The 0.3.27 release can miss a new file when the parent declaration arrives
in an earlier sync. The [CI installer](../scripts/ci/install-ridx.sh) uses
[Rust Intelligence 0.7.4](https://github.com/alex09x/rust-intelligence/releases/tag/v0.7.4).
Check that `ridx --version` reports commit `cd8adcbd` for that release.
Install the matching `ridx-driver` beside it. Both are built with Rust 1.101.0, so the node needs
that toolchain with the `rust-src` component, from which the driver makes the index of the standard
library. Versions 0.6.0 and 0.6.1 need Rust 1.100.0 instead. With 0.7.x, prod-code 0.9.1 refuses some
moves of Rust modules, so update prod-code first. The gateway puts the service user's tool
directories first, so check for an older installation there.

Since 0.4.1 the server waits at least 30 seconds before it indexes a small saved change. The
gateway sets `RIDX_REINDEX_ON_SAVE=1` to index at once. A prod-code 0.6.0 gateway does not: set the
variable in its service environment before installing 0.4.1 or later.

## Updating Rust Intelligence

Put `ridx-driver` and `ridx` in place and restart the gateway in one step, while the node is idle.
A server that runs while its file is replaced on Linux builds no index any more and answers from the
last one. A gateway of prod-code 0.9.0 or later starts the new server with the next question, and an
editor's own one after the next saved file. Older gateways have to be restarted.

A new version can build every index anew. The one of before answers meanwhile. After its restart the
gateway loads the workspaces used last, one after the other.

Rust Intelligence 0.6.0 and later delete indexes of a checkout that nobody used for 7 days, and files
of the shared cache (`~/.cache/ridx`) after 30 days. `RIDX_CLEAN=0` keeps them. No version reads the
cache of another one, so when the disk is short, delete `~/.cache/ridx` while the gateway is stopped.
With 0.6.0 the next build of an index makes the files again. With 0.5.x delete `target/ridx` of the
checkouts too, or their indexes stay without the dependencies.

A gateway of prod-code 0.9.0 or later starts Rust Intelligence 0.6.0 for the tools without the
`cargo check` that it runs after each saved file. That check compiles every dependency a second time,
into `target/ridx-flycheck` of each checkout. The directory can be deleted after the update where no
editor uses the node. The tools read the result of the check only for files of a crate that is not in
the index because it does not compile, and `code_check` shows the same errors.

An editor has a server of its own, which keeps the check. When the node has no memory for one, the
editor shares the server of the tools and gets the errors of its open files only.
`RIDX_CHECK_ON_SAVE=0` in the service environment turns the check off for editors as well. An
editor's own server then shows no errors of the compiler, only unclosed brackets and the like.

## `detected conflict` while installing a component

`code_test`, `code_check`, `code_lint` or `prod-code exec -- cargo …` ends before building:

```
info: downloading component llvm-tools
info: rolling back changes
error: failed to install component: 'llvm-tools-preview-x86_64-unknown-linux-gnu', detected conflict: 'lib/rustlib/x86_64-unknown-linux-gnu/lib/libLLVM-22-rust-1.98.1-stable.so'
```

The same project works on another node, and keeps failing on this one.

### What it means

The message reads as if two components of the project could not be installed together, for
example `rustc-dev` and `llvm-tools-preview`. They can. rustup stops because the toolchain
directory already holds a file the component is about to install, and no installed component
owns that file: rustup has no record of where it came from, so it will not overwrite it.

Such a file is left behind when rustup loses track of an install. Two installs into the same
toolchain at the same moment do that. Starting from a toolchain with neither component:

```
$ rustup component add --toolchain 1.98.1 llvm-tools-preview &
$ rustup component add --toolchain 1.98.1 rustc-dev &
$ wait        # both exit 0
```

Both sets of files are now in the toolchain, but `lib/rustlib/multirust-config.toml` lists
only the component whose process wrote it last. rustup takes the other one as not installed,
and the next command that asks for it fails with `detected conflict` on its first file. An
install that is killed half way leaves the same kind of state.

On a node this happens when a toolchain is new there and several commands that need it, with
different component lists, start together.

### Check

`scripts/rustup-unowned-files.sh` lists, for every toolchain on the machine, the files no
installed component owns. It only reads. Run it on the node:

```
$ ssh <node> 'bash -s' < scripts/rustup-unowned-files.sh
1.97.1-x86_64-unknown-linux-gnu: 0 file(s) no installed component owns
1.98.1-x86_64-unknown-linux-gnu: 2 file(s) no installed component owns
    lib/rustlib/x86_64-unknown-linux-gnu/lib/libLLVM-22-rust-1.98.1-stable.so
    lib/rustlib/x86_64-unknown-linux-gnu/lib/libLLVM.so.22.1-rust-1.98.1-stable
```

The file the error names is in the list: that confirms the cause. Files a tool wrote into a
toolchain on its own, such as a `Cargo.lock` under `lib/rustlib/src` or a `.DS_Store`, are
listed too and do no harm, because no component ships a file of that name.

A file that an installed component does own is a different problem: the project asks for two
components that ship the same file, and no repair on the node changes that.

### Repair

On the node, for the toolchain and the component the error names:

1. Move the listed files that belong to the failing component out of the toolchain
   directory. Moving keeps them until the install has succeeded.
2. Install the component: `rustup component add --toolchain 1.98.1 llvm-tools-preview`.
3. Run the script again: the toolchain reports `0 file(s)`, and the component is in
   `lib/rustlib/components`. Delete the files moved in step 1.

If the install in step 2 names another file, that file is a leftover of the same lost install:
move it out as well and repeat.

Removing and installing the whole toolchain (`rustup toolchain uninstall`, then
`rustup toolchain install` with the components the projects need) is the blunt form of the
same repair, and takes every other component of that toolchain with it for a few minutes.

### Avoid it

Install a toolchain a node has not seen yet once, with every component the projects on that
node ask for, before commands that need it run side by side:

```
$ rustup toolchain install 1.98.1 --component rustc-dev --component llvm-tools-preview --component rust-src
```
