# Set up prod-code with a coding agent

Use an agent with shell access on your laptop. Choose SSH aliases that you
already use and trust. The agent will need permission to install executables
and run a disposable project on each host. Keep private keys and passwords
out of chat.

## Agent skill

The client embeds the [search skill](../skills/prod-code/SKILL.md). The repository
installer installs it for existing Codex, Claude Code, Gemini CLI, Antigravity,
OpenCode and Pi profiles. Set `PROD_CODE_INSTALL_SKILLS=0` to skip automatic
installation or refresh. After installing with Homebrew, run
`prod-code skill install` yourself.
Server installs leave agent profiles alone.

Run `prod-code skill status` to inspect the current user's profiles offline.
Run `prod-code skill install` after adding an agent or copying a binary by hand.
It writes `skills/prod-code-search/SKILL.md` in each detected profile and
keeps a copy of the installed text to protect edits on the next update.
It leaves other skills, MCP settings and hooks alone. Reload the agent's
skills or open a new session. To uninstall, remove the `prod-code-search`
directory after checking it for local edits.

## Copy prompt

Paste the whole block into the agent. It will ask which machines to use
and whether to keep them running. [Open the plain text](../scripts/packaging/setup-prompt.txt).

```text
Install prod-code on this computer and the build hosts I choose.
Follow https://github.com/alex09x/prod-code/blob/main/docs/agent-setup.md
Ask for my SSH aliases, language, editor and whether I want a trial
or a persistent setup. Show the plan and ask before making changes.
Use existing SSH trust and matching verified releases. Keep gateways
private. Never request secrets in chat or overwrite unrelated settings.
Test each host with a disposable project before using my repositories.
Report the executor, definition and test results, failures and rollback.
```

## Instructions for the agent

1. Ask for the trusted SSH aliases, language, editor and mode in one message.
   A trial ends with Ctrl-C. A persistent setup registers workers and can
   start at login. Explain that each selected account can run commands and
   receive source. Do not scan the network or request passwords, keys or
   tokens. Use only the existing SSH configuration and verified host keys.
2. Identify the installed client with `command -v prod-code` and
   `prod-code --version`. Record existing settings before proposing any
   changes. Check the [release](https://github.com/alex09x/prod-code/releases/latest)
   and open the guide at that tag. If the guide or commands are missing,
   explain the version limitation and offer [manual installation](distribution.md).
   Do not assume the default branch matches an installed binary.
   Inventory the machines, toolchains, storage, running jobs, services and
   existing registrations. Show which files and processes would change,
   the storage location, the rollback plan and any missing prerequisites.
   Get approval before installing or restarting anything.
3. Use the [verified installer](../scripts/packaging/install.sh) from the
   chosen release with `VERSION` set to its tag and the `client` argument.
   Use `PROD_CODE_INSTALL_DIR` to keep previous versions. Alternatively,
   [Homebrew](distribution.md#homebrew) installs both commands. Check the
   actual executable path and version. Reuse a matching installation.
4. Check `prod-code setup --help` and `prod-code doctor --help`. For each
   supplied alias, run the [trial](ssh-trial.md) with `--dry-run` first.
   Describe the source copy and the privileges of the gateway account.
   Never change host verification or ask for credentials in chat. If login
   requires interaction, stop for the user on that host and continue with
   other selected hosts.
5. For **persistent setup**, follow [Register a worker](#register-a-worker)
   below. For a **trial**, start one foreground trial per alias in a terminal the user
   can keep open. Choose the requested language. Record the gateway address,
   version and available tools. Require an expected failure, a definition in
   the sample, then a passing test on the same confirmed executor. A healthy
   status alone does not establish that the test ran. Report any failure
   with its last successful step. Leave other hosts running.
6. In trial mode set the two printed environment variables only for the
   chosen client. In persistent mode use the coordinator. Remove stale
   direct endpoint overrides only with approval. Preview settings with
   `prod-code node config codex --node build-box` for example. Substitute
   the chosen alias and client from `prod-code node config --help`.
   For MCP use `prod-code mcp` over stdio. For LSP see the
   [editor guide](../REFERENCE.md#in-an-editor). Show the proposed configuration
   diff and get approval before editing. Preserve unrelated entries. Check
   for existing registrations on a second run. If client discovery or an
   actual tool call cannot be tested, say so.
7. Give the user one row per host with the alias, client and server versions,
   endpoint, executor, definition, failing and passing tests, and any skipped
   checks. Include the exact terminal to stop with Ctrl-C, the previous
   settings and the files created. Restore only changes from this trial on
   request. Never remove a shared installation or an existing workspace.

## Register a worker

Use version 0.4.0 or later with matching client and server. A trial gateway
is temporary. Register a separately installed, long-running gateway.

1. On each approved host, [install the server](distribution.md) with the
   `server` argument. For a new installation use a private workspace
   directory and bind to `127.0.0.1:9400`. Use a free port if occupied.
   For an existing installation, [upgrade one host at a time](workers.md#upgrade-or-roll-back).
2. With approval, configure the host's user service as described in
   [worker startup](workers.md#start-a-remote-gateway-at-login). Verify the
   server version and PID on that host. Never replace an unrelated service.
3. On the laptop, run `prod-code node list`. For an unregistered host use
   `prod-code node add --ssh build-box` with its real alias and add
   `--port 9500` if you chose port 9500. Wait for a fresh ready status.
   When requested, enable [coordinator startup](workers.md#start-at-login).
   A local worker is separate and requires explicit opt-in.
4. Check each host from a fresh terminal without a direct remote or pin.
   Compare the PID and version from `PROD_CODE_NODE=build-box prod-code status --json`
   with the host's service. Run the [disposable Go example](../README.md#run-one-test-from-the-laptop)
   with `PROD_CODE_NODE` set to that alias for all three commands. For Rust,
   use a temporary Cargo project with a failing test, find the definition
   and fix the test subject. For other languages agree on a small test first.
   Skip a host that fails verification and report it separately.
5. For rollback remove only a registration you created with
   `prod-code node remove build-box`. Restore any previous service, binary
   and client settings. Retain SSH settings, project storage and caches.

Trial verification with `--language` supports Go and Rust. For other
languages setup can check status, but the agent must verify the toolchain
separately. A configuration preview alone does not prove an editor works.

## Check the client

Run `prod-code node config CLIENT --node ALIAS` to preview a fragment.
Keep a copy of the previous entry and merge just the requested change.
Restart the client and run the same check again. When removing the
integration, restore the previous entry and leave other servers intact.

| Client | Preview | What to check in the application |
| --- | --- | --- |
| Codex | `codex` | Discover the tools, call `code_definition` and run `code_test` on the sample. |
| Claude Code | `claude` | Check `claude mcp get prod-code`, then call both tools. |
| Qwen Code | `qwen` | Check `qwen mcp list`, then call both tools. |
| Antigravity | `antigravity` | For the CLI, check `agy mcp list`, then call both tools. |
| VS Code | `vscode` | The preview configures MCP. For LSP, [configure the language client](../REFERENCE.md#in-an-editor) and jump to a definition. |
| Zed | `zed` | Select the [language server](../editors/zed/README.md) and jump to a definition. |

In the 0.4.0 integration checks, Codex completed both calls. Zed and VS Code
resolved a Rust definition through LSP. VS Code used a separate language
server configuration. Claude Code, Qwen Code and Antigravity listed the
server, but tool calls inside those clients remain unverified.
