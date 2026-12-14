# Try a build machine over SSH

Check `prod-code setup --help` first. These commands require a client built
with setup and doctor. They are absent from the v0.3.76 downloads.
The matching gateway must be on the [release page](https://github.com/alex09x/prod-code/releases).

Use trusted machines. The gateway runs commands as your SSH user and receives
a copy of each project you send it. Other users on a shared host may also
reach loopback ports.

## Connect

Install Git and OpenSSH on the laptop. Use an existing SSH alias with a
verified host key and noninteractive login. The build machine needs Python 3,
curl, at least 512 MiB free for the trial, and space for your actual build.
For Go install Go and gopls there. For Rust install Cargo, Mitts, ridx and
its matching driver.

Preview the plan without connecting, then start the trial.

```sh
prod-code setup --ssh build-box --language go --dry-run
prod-code setup --ssh build-box --language go
```

The client forwards a free local port to loopback port 19400 on the remote
host. The installer verifies the binary in a separate directory under
`~/.local/share/prod-code/trials/<version>`. Setup starts a private gateway,
checks its process ID and version, and sends a disposable Go example.
The first test fails. The client finds Double, fixes it, and checks that the
test passes on the same executor. Look for `PASS TestDouble` and its address.
Use `--language rust` for Rust. Omit the language for a status check only.

Leave this terminal open. Copy the two printed export commands into a second
terminal. To repeat the check independently, run

```sh
prod-code doctor --remote "$PROD_CODE_REMOTE" --language go
```

Now open a checkout you want to mirror. Start the editor or agent with
those environment variables. The pin keeps requests on the selected host.

## Stop or recover

Press Ctrl-C in the first terminal. The launcher stops its child and removes
the temporary workspace. The versioned binary remains. Close the second
terminal or restore its previous environment. After a disconnect, run setup
again and use the new exports. No login service is installed.

If the gateway reports low disk space, use `--storage /vol/builds` to select
an existing writable directory on another disk on the SSH host. Setup creates
and removes a private subdirectory there. The versioned executable stays in
your home directory. The gateway still checks the selected disk.

If the remote port is busy, add `--gateway-port 19401`. For another host,
start a separate trial with its own alias. For a direct connection on a
trusted network, see [manual setup](distribution.md).
