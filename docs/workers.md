# Workers in 0.4.0

Use matching client and gateway builds. These commands are for 0.4.0 and
are absent from the 0.3.76 release. Existing network listeners must migrate
to loopback with SSH or to mutual TLS before upgrading. Workers no longer
announce themselves via UDP. Register each one explicitly. There is no
multicast listener or peer heartbeat exchange. Old `Gossip` messages are
rejected. Upgrade both ends and read `nodes` in `prod-code cluster --json`.
An address remembered from an earlier placement cannot expand your worker list.

## A remote build machine

Install the [gateway](distribution.md) and tools on the build machine.
Keep the gateway listening on 127.0.0.1:9400. On your laptop, check that
your SSH alias already works without a password prompt and that the host key
has been verified. Use a dedicated unprivileged account. Clients can run
commands with that account's permissions.

```sh
prod-code node add --ssh build-box
prod-code node list
```

Registration starts a per-user coordinator. It keeps an OpenSSH forward
from a private Unix socket to the worker's loopback interface. Use
`--port 9500` if the remote worker uses port 9500. Retry delays grow to
30 seconds. The coordinator checks readiness every five seconds and reports
each worker's version, sessions, engines and the age of the last observation.
Snapshots older than 15 seconds cannot be used for placement. Registration alone does not
verify readiness. For a one-off install see the [SSH trial](ssh-trial.md).

## An optional worker on this machine

Install prod-code-server beside prod-code on a machine where you intend
to run builds. For example, on a Mac with Xcode, run

```sh
prod-code node add --local --engines swift
prod-code node list
```

The local worker listens on a Unix socket only. Omitting the engine list
enables all installed engines. The coordinator does not run a local worker
unless you register one. Repeating an identical registration keeps one entry.

## Choose a worker

Unset old `PROD_CODE_REMOTE` and `PROD_CODE_PIN_NODE` settings before using
the registry. Restart long-lived clients after changing the list. The client
asks the coordinator to choose among the registered endpoints over a private
Unix socket. The coordinator checks the requested engine and OS, pressure,
load and which worker already has the project open. To run on one worker, name it:

```sh
prod-code exec --pin-node build-box -- hostname
```

`--remote build-box` works too, and `--remote build-box,other-box` limits the choice
to those workers. `PROD_CODE_NODE=build-box` selects one for a whole session, and
`pin = "build-box"` under `[cluster]` in `prod-code.toml` does it for a checkout.
A `--remote` endpoint that is not registered is dialed directly.
Addresses shown beside registered names are routing IDs. They select a worker in
the same options, but no process listens on them.
After `prod-code exec`, run `prod-code pull --list build` in the same checkout
to list the last executor's files. A pin or worker selection still limits
which machine can answer. For a specific registered worker, use
`prod-code pull --pin-node build-box --list build`.

Run `prod-code node stop` before upgrading. Run `prod-code node start` after
login or to restart the registered workers. Use `prod-code node serve` for
foreground supervision. `prod-code node remove local` removes only the local
registration. Remote gateways and project data stay on their hosts.
Use `prod-code node restart` to reconnect all registered workers. This interrupts
active sessions, so finish running jobs first. See
`~/.prod-code/nodes/coordinator.log` for SSH startup errors.

## Start a remote gateway at login

The laptop coordinator manages tunnels. Each remote machine needs its own
gateway process. For a trial, `prod-code setup --ssh build-box` runs that
process until Ctrl-C. For a persistent worker, install the server first and
use the host's service manager. Never start two workers on the same port
or against the same storage directory.

On Linux with a systemd user manager, save this as
`~/.config/systemd/user/prod-code-gateway.service` for a new worker.
Adapt the executable path and PATH to the installed server and toolchain.
An existing service may already set these and other environment variables.

```ini
[Unit]
Description=prod-code gateway

[Service]
ExecStart=%h/.local/bin/prod-code-server --bind 127.0.0.1:9400 --storage %h/prod-code-workspaces
Environment=PATH=%h/.local/bin:%h/.cargo/bin:/usr/local/bin:/usr/bin:/bin
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
```

Run `systemctl --user daemon-reload`, then
`systemctl --user enable --now prod-code-gateway.service`.
Check `systemctl --user status prod-code-gateway.service` and
`journalctl --user -u prod-code-gateway.service`. The service follows the
user manager's lifetime. For startup before login, ask the host administrator
about lingering. Undo with `systemctl --user disable --now prod-code-gateway.service`.

On macOS use a user LaunchAgent. Save the following as
`~/Library/LaunchAgents/codes.prod.gateway.plist` for a new worker.
Replace every `/Users/example` with the actual home directory and adjust
the server path if you installed with Homebrew. launchd requires absolute
paths. Set PATH to include the language tools installed on this host.

```xml
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>Label</key><string>codes.prod.gateway</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/example/.local/bin/prod-code-server</string>
    <string>--bind</string><string>127.0.0.1:9400</string>
    <string>--storage</string><string>/Users/example/prod-code-workspaces</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>/Users/example/.local/bin:/Users/example/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>StandardErrorPath</key><string>/Users/example/Library/Logs/prod-code-gateway.log</string>
</dict>
</plist>
```

While logged in to the desktop, run
`launchctl bootstrap "gui/$(id -u)" "$HOME/Library/LaunchAgents/codes.prod.gateway.plist"`.
Check `launchctl print "gui/$(id -u)/codes.prod.gateway"` and
`~/Library/Logs/prod-code-gateway.log`. To unload it, use
`launchctl bootout "gui/$(id -u)/codes.prod.gateway"`. Move the plist out
of LaunchAgents to prevent startup at the next login.

On the laptop, [register the SSH alias](#a-remote-build-machine) once.
Check `PROD_CODE_NODE=build-box prod-code status --json`. Compare
`server_pid` to the PID from the remote service manager. Confirm the
expected version and language tools before sending a project.

## Start at login

Login startup is optional. Run these commands as the user who owns the registry.

```sh
prod-code node autostart enable
prod-code node autostart status
```

The next login starts the coordinator through a macOS LaunchAgent or a Linux
systemd user unit. The service uses the installed executable's absolute path.
Enable it again if you move the client. The service needs access to the same
SSH configuration and noninteractive key as your terminal. After sleep,
unreachable workers drop out of placement until a fresh check succeeds.
Run `prod-code node list` to check their state.

For Linux service output use `journalctl --user -u prod-code-coordinator.service`.
Use `prod-code node autostart disable` to remove the login definition, then
`prod-code node stop` to stop this session. Neither command removes registered
workers, project storage or the SSH configuration.

## Upgrade or roll back

Record `prod-code --version`, `prod-code-server --version` and
`prod-code node list`. Finish any running jobs and stop the coordinator.
Keep the previous client and gateway together in a versioned directory.
Install the new pair into a separate directory using `VERSION` and
`PROD_CODE_INSTALL_DIR` as described in [the installer guide](distribution.md).
Run the new client by its absolute path, start the coordinator and check
each worker's version. Upgrade remote gateways separately on their hosts.

To roll back, stop the new coordinator and run the previous pair from their
original directory. Re-enable login startup from that directory if needed.
Versions before 0.4.0 have no node registry. Keep their gateway on loopback
behind SSH and follow the manual connection instructions. Retain project
storage and SSH settings when removing a version.

For example, stage one new server alongside the running version. In an
empty directory on the build host, inspect the downloaded script first.

```sh
curl -fsSLo install.sh https://prod.codes/install.sh
export VERSION=v0.4.0
export PROD_CODE_INSTALL_DIR="$HOME/.local/share/prod-code/releases/$VERSION"
sh install.sh server
"$PROD_CODE_INSTALL_DIR/prod-code-server" --version
```

After draining the worker, change the service's executable to that absolute
path and retain the old configuration for rollback. For systemd, reload
the user manager and restart the unit. For launchd, unload and bootstrap
the edited plist. On the laptop use a matching client, check the PID and
run one disposable test through the registered alias. Continue to the next
worker only after the test passes. If it fails, restore the saved service
definition and previous pair, then verify their live versions again.

## Isolated Linux worker

On the Linux host, run the [Docker launcher](../scripts/packaging/docker-worker.sh)
as a non-root user with a trusted local image containing your toolchain,
glibc and dependencies. Use a local Docker engine. The container has no
network, no Docker socket and no mount of your home directory. Its writable
workspace lives in memory and disappears on exit. Dependencies must already
be available offline. The launcher limits CPU, memory and process count.
Containers share the host kernel. Use a dedicated VM for untrusted builds.

```sh
sh scripts/packaging/docker-worker.sh my-toolchain:local
```

Keep it open. On the laptop, replace the path below with the exact socket
printed by the launcher. The SSH server must permit Unix socket forwarding.

```sh
prod-code node add --ssh build-box --remote-socket /tmp/prod-code-worker.EXAMPLE/worker.sock
```

Remove the registration and stop the launcher with Ctrl-C after the trial.
