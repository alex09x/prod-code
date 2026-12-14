# Set up prod-code with a coding agent

Use an agent with shell access on your laptop. Choose SSH aliases that you
already use and trust. The agent will need permission to install executables
and run a disposable project on each host. Keep private keys and passwords
out of chat.

## Copy prompt

Replace the bracketed fields. Use the copy button on the block or open
the [plain text](../scripts/packaging/setup-prompt.txt).

```text
Set up prod-code for a temporary trial. My SSH aliases are [aliases].
My language is [Go or Rust]. My editor or agent is [name].
Read docs/agent-setup.md from the matching alex09x/prod-code release.
First show the planned hosts and file changes. Ask about missing fields.
Use only my chosen aliases and existing SSH trust. No sudo, public ports,
permanent services or changes to other clients. Keep my repositories
private until I explicitly choose one. Verify each host with an isolated
test and definition lookup. Show the actual executor and how to undo
your changes. Report partial failures separately.
```

## Instructions for the agent

1. Identify the installed client with `command -v prod-code` and
   `prod-code --version`. Record existing settings before proposing any
   changes. Check the [release](https://github.com/alex09x/prod-code/releases/latest)
   and open the guide at that tag. If the guide or commands are missing,
   explain the version limitation and offer [manual installation](distribution.md).
   Do not assume the default branch matches an installed binary.
2. For a new client use the [verified installer](../scripts/packaging/install.sh)
   from that tag, with `VERSION` set to the same tag and the `client` argument.
   Use a dedicated directory via `PROD_CODE_INSTALL_DIR` if an installation
   already exists. Keep the original binary. Check the version again.
3. Check `prod-code setup --help` and `prod-code doctor --help`. For each
   supplied alias, run the [trial](ssh-trial.md) with `--dry-run` first.
   Describe the source copy and the privileges of the gateway account.
   Never change host verification or ask for credentials in chat. If login
   requires interaction, stop for the user on that host and continue with
   other selected hosts.
4. Start one foreground trial per alias in a separate terminal the user
   can keep open. Choose the requested language. Record the gateway address,
   version and available tools. Require an expected failure, a definition in
   the sample, then a passing test on the same confirmed executor. A healthy
   status alone does not establish that the test ran. Report any failure
   with its last successful step. Leave other hosts running.
5. Set the two printed environment variables only for the chosen client.
   For MCP use `prod-code mcp` over stdio. For LSP see the
   [editor guide](../REFERENCE.md#in-an-editor). Show the proposed configuration
   diff and get approval before editing. Preserve unrelated entries. Check
   for existing registrations on a second run. If client discovery or an
   actual tool call cannot be tested, say so.
6. Give the user one row per host with the alias, client and server versions,
   endpoint, executor, definition, failing and passing tests, and any skipped
   checks. Include the exact terminal to stop with Ctrl-C, the previous
   settings and the files created. Restore only changes from this trial on
   request. Never remove a shared installation or an existing workspace.

The SSH trial needs a client that includes setup and doctor. These commands
are absent from v0.3.76. The complete prompt has not yet been verified with
Codex, Claude Code, Antigravity or Qwen Code.
