/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! prod-code client: ultra-thin CLI bridge for editors and AI coding agents over 10G LAN.

use anyhow::{Context, Result};
use std::env;

mod cert;
mod cli;
pub mod commands;
mod doctor;
mod lsp_bridge;
mod package;
mod pin;
mod setup;
mod skill;
mod timing;
mod update;
mod validation;
pub mod workspace;

use cli::*;
use commands::*;
use lsp_bridge::*;
use timing::*;
use workspace::*;

#[tokio::main]
async fn main() {
    let mut failure_code = 1;
    if let Err(e) = run_cli(&mut failure_code).await {
        eprintln!("Error: {e:#}");
        eprintln!(
            "\n💡 If this is an unexpected error or a bug in prod-code, please report it:\n\
             - Via CLI: prod-code report-issue --title \"...\" --body \"...\" (automatically sanitizes hostnames, LAN addresses, and home paths)\n\
             - On GitHub: https://github.com/alex09x/prod-code/issues (manually remove hostnames, LAN addresses, home paths, and credentials before posting)\n\
             - A Rust answer that misses or gets wrong what is in the code comes from Rust Intelligence: also report it at https://github.com/alex09x/rust-intelligence/issues with the command, what came back, what you expected and a minimal reproduction"
        );
        std::process::exit(failure_code);
    }
}

/// Runs the command line; `failure_code` becomes what the process exits with on an error.
async fn run_cli(failure_code: &mut i32) -> Result<()> {
    let mut startup = QueryTiming::labelled("startup");
    let (mut cli, mut remote_typed, drop) = cli::argv::parse_any(env::args().collect());
    *failure_code = cli::failure_code(cli.command.as_ref());
    if let Some(Commands::Ops(OpsCommands::Skill { action })) = &cli.command {
        return skill::run(*action);
    }
    if let Some(result) = setup::early(&mut cli, &mut remote_typed).await {
        return result;
    }
    startup.mark("parse_args");

    // The workspace's configuration, its node pin included, is read before any endpoint is
    // discovered (#1793).
    let cwd_root = env::current_dir()
        .ok()
        .map(|d| find_workspace_root(&d).unwrap_or(d));
    startup.mark("workspace_root");
    let policy = pin::startup_policy(&cli, remote_typed, cwd_root.as_deref())?;
    let pinned = policy.is_pinned();

    let mut remote_spec = cli.remote.clone();
    if !remote_typed
        && !pinned
        && env::var_os("PROD_CODE_REMOTE").is_none()
        && env::var_os("PROD_CODE_CLUSTER").is_some()
    {
        remote_spec = "auto".to_string();
    }
    // A strict pin narrows the configured endpoint set.
    let seeds = if pinned {
        policy.allowed()
    } else {
        prod_code_mcp::cluster::parse_remotes(&remote_spec)?
    };
    // Handing back a copy needs no node for this checkout, which may be gone, and a pin limits
    // where work runs, not where a copy is removed: every node the seeds lead to is asked, typed
    // with `--remote` or not, before anything else.
    if let Some(drop) = &drop {
        startup.report();
        let all = drop_seeds(&seeds, pinned.then_some(remote_spec.as_str()));
        let (target, path) = (drop.target.as_deref(), drop.path.as_deref());
        return run_drop(target, path, drop.wait, &all, cwd_root.as_deref()).await;
    }
    let remotes = if pinned {
        seeds.clone()
    } else {
        prod_code_mcp::cluster::discover_nodes(&seeds).await
    };
    startup.mark("discover_nodes");
    // Placement follows the origin repository: every worktree lands on the node that holds
    // the origin's copy, so seeding from that copy and the shared cargo target directory
    // work. The workspace name itself stays per worktree (`<repo>--wt-<hash>`).
    let cwd_workspace = cwd_root
        .as_deref()
        .map(|root| {
            let identity = prod_code_mcp::sync::workspace_identity(root);
            identity.base.unwrap_or(identity.name)
        })
        .unwrap_or_default();
    startup.mark("workspace_identity");
    // The engine a query needs is that of the nearest project of the file it names (or of
    // the current directory): a SwiftPM package inside a Rust repository must land on a
    // macOS node even though the repository root is Rust.
    let local_source = match (&cli.command, cwd_root.as_deref()) {
        (Some(Commands::Query(QueryCommands::Source { path, .. })), Some(root)) => !matches!(
            prod_code_mcp::remote_fs::checkout_source_path(root, path),
            Ok(None)
        ),
        _ => false,
    };
    let (cwd_subproject, cwd_engine) = if matches!(
        cli.command,
        Some(Commands::Query(
            QueryCommands::Grep { .. } | QueryCommands::Search { .. }
        ))
    ) || local_source
        || cli::can_defer_html_definition(cli.command.as_ref(), cwd_root.as_deref())
    {
        // Text search and checkout reads do not need the target file's language server.
        (None, None)
    } else {
        cwd_root
            .as_deref()
            .map(|root| {
                let tokens = command_path_tokens(cli.command.as_ref());
                let cwd = env::current_dir().unwrap_or_else(|_| root.to_path_buf());
                let hint = placement_hint(root, &cwd, &tokens);
                if matches!(
                    cli.command,
                    Some(Commands::Run(
                        RunCommands::Check { .. }
                            | RunCommands::Lint { .. }
                            | RunCommands::Test { .. }
                            | RunCommands::Benchmarks { .. }
                    ))
                ) {
                    prod_code_mcp::verify::verify_project(root, Some(&hint))
                } else {
                    prod_code_mcp::sync::engine_project(root, &hint)
                }
            })
            .unwrap_or((None, None))
    };
    // A nested project of another language is placed under its own key, so its node does not
    // displace the checkout's own placement and back again on the next query (#125).
    let placement_key = match (&cwd_subproject, cwd_engine) {
        (Some(_), Some(engine)) => format!("{cwd_workspace}#{engine}"),
        (None, Some(engine))
            if cwd_root
                .as_deref()
                .and_then(prod_code_mcp::sync::expected_engine)
                != Some(engine) =>
        {
            format!("{cwd_workspace}#{engine}")
        }
        _ => cwd_workspace.clone(),
    };
    // An editor's server names its language, which may not be the root's: a Swift package's
    // server in a Rust checkout goes to a macOS node, under a key of its own (#332).
    let lsp_engine = match &cli.command {
        Some(Commands::Ops(OpsCommands::Lsp {
            language: Some(language),
            ..
        })) => Some(
            prod_code_client::editor_files::engine_for_language(language).with_context(|| {
                format!(
                    "prod-code lsp has no server for `{language}`: use rust, go, c, cpp, \
                     python, typescript, javascript or swift"
                )
            })?,
        ),
        _ => None,
    };
    let placement_key = match lsp_engine {
        Some(engine) if Some(engine) != cwd_engine => format!("{cwd_workspace}#{engine}"),
        _ => placement_key,
    };
    let cwd_engine = lsp_engine.or(cwd_engine);
    startup.mark("engine_project");

    if let Some(Commands::Ops(OpsCommands::Cluster { json, rebalance })) = cli.command {
        startup.report();
        let cluster_root = cwd_root.as_deref().map(|root| {
            cwd_subproject
                .as_deref()
                .map_or_else(|| root.to_path_buf(), |subproject| root.join(subproject))
        });
        return run_cluster(
            &remotes,
            &placement_key,
            cwd_engine,
            cluster_root.as_deref(),
            json,
            rebalance,
        )
        .await;
    }
    if let Some(Commands::Ops(OpsCommands::Resolve { domain, json })) = cli.command {
        startup.report();
        return run_resolve(&domain, json).await;
    }
    // Forgetting an address needs no node for this checkout, and must not wait for one: the
    // checkout may have been placed on the very node that is gone (#1973).
    if let Some(Commands::Ops(OpsCommands::ForgetPeer { address })) = &cli.command {
        startup.report();
        return run_forget_peer(&remotes, address).await;
    }

    // A Go module whose cgo includes macOS headers builds only on macOS; a Linux node would
    // report the headers as missing on every check (#248).
    let macos_cgo = match (cwd_root.as_deref(), cwd_engine) {
        (Some(root), Some("go")) => prod_code_mcp::sync::macos_only_cgo(
            &cwd_subproject
                .as_deref()
                .map_or_else(|| root.to_path_buf(), |sub| root.join(sub)),
        ),
        _ => None,
    };
    startup.mark("macos_only_cgo");
    let artifact_node = pin::artifact_node(&cli, &policy, cwd_root.as_deref());
    // Pinned status and shell commands need a live gateway, not the checkout's language server.
    let engine_for_pick = match cli.command.as_ref() {
        // An explicit Go command needs a Go worker even when the coordinator
        // supplied a closed list. Keep a single manually selected shell target.
        Some(Commands::Run(RunCommands::Exec { command, .. }))
            if remotes.len() > 1 && command.first().is_some_and(|arg| arg == "go") =>
        {
            Some("go")
        }
        Some(
            Commands::Ops(
                OpsCommands::Status { .. }
                | OpsCommands::Pull { .. }
                | OpsCommands::Sync { pull: true, .. },
            )
            | Commands::Run(RunCommands::Exec { .. }),
        ) if pinned => None,
        _ => cwd_engine,
    };
    let os_for_pick =
        if pinned && matches!(cli.command, Some(Commands::Ops(OpsCommands::Status { .. }))) {
            None
        } else {
            macos_cgo.as_ref().map(|_| "macos")
        };
    let picked = if let Some(node) = artifact_node {
        Ok(node)
    } else if pinned {
        prod_code_mcp::cluster::pick_pinned_node(
            &remotes,
            &placement_key,
            engine_for_pick,
            os_for_pick,
        )
        .await
        .with_context(|| format!("this workspace is {}", policy.describe()))
    } else {
        prod_code_mcp::cluster::pick_node(&remotes, &placement_key, engine_for_pick, os_for_pick)
            .await
    }
    .map_err(|err| match &macos_cgo {
        Some((file, named)) => err.context(format!(
            "this Go module uses macOS-only cgo ({file}: {named})"
        )),
        None => err,
    });
    // A bug report needs no workspace: the node only fills in one line of it, and a checkout
    // the cluster cannot place is exactly what may need reporting (#307).
    if let Some(Commands::Ops(OpsCommands::ReportIssue {
        title,
        body,
        body_file,
        private_ref,
        force,
        dry_run,
        allow_private_names,
        labels,
    })) = cli.command
    {
        startup.report();
        let unplaced = picked.as_ref().err().map(|err| format!("{err:#}"));
        return run_report_issue(
            picked.ok(),
            unplaced,
            ReportArgs {
                title,
                body,
                body_file,
                private_ref,
                force,
                dry_run,
                allow_private_names,
                labels,
            },
        )
        .await;
    }
    // Update needs no workspace or cluster connection: it interacts with GitHub releases.
    if let Some(Commands::Ops(OpsCommands::Update { check, force, tag })) = cli.command {
        startup.report();
        return update::run_update(check, force, tag).await;
    }
    // Package management needs no specific project workspace.
    if let Some(Commands::Ops(OpsCommands::Package { subcommand })) = cli.command {
        startup.report();
        match subcommand {
            package::PackageSubcommands::Status { json } => {
                return package::run_package_status(json).await;
            }
            package::PackageSubcommands::Verify => return package::run_package_verify().await,
            package::PackageSubcommands::Install { force, tag, system } => {
                return package::run_package_install(force, tag, system).await;
            }
            package::PackageSubcommands::Sync { node } => {
                let r = node.or_else(|| picked.ok());
                return package::run_package_sync(r).await;
            }
        }
    }
    // PKI certificate management runs locally without a cluster connection.
    if let Some(Commands::Ops(OpsCommands::Cert { cmd })) = cli.command {
        startup.report();
        return cert::run_cert(cmd).await;
    }
    if let Some(Commands::Ops(OpsCommands::Status { json })) = cli.command {
        startup.report();
        let target = if pinned && seeds.len() == 1 {
            seeds[0]
        } else if pinned {
            picked?
        } else {
            picked.unwrap_or(seeds[0])
        };
        let note = if !pinned && target.ip().is_loopback() && target.port() != 9400 {
            Some("loopback forward".to_string())
        } else {
            None
        };
        return run_status_probe(target, json, note).await;
    }
    // Metrics ask every node and need no node for this checkout: a checkout no node can take
    // is just when they help to see why (#1493). Errors of the queries themselves still show.
    if let Some(Commands::Ops(OpsCommands::Metrics { since, json })) = cli.command {
        startup.report();
        return run_metrics(&remotes, since, json).await;
    }
    // An editor learns why its server could not start from the answer to its `initialize`,
    // not from a process that is gone before it asks (#338).
    if let (true, Err(err)) = (cli::argv::starts_an_editor_session(&cli), &picked) {
        return refuse_lsp(err).await;
    }
    // Likewise, an MCP client expects the stdio server to complete `initialize` and `tools/list`
    // rather than closing the transport pipe at startup (#1080); `tools/call` will rediscover a
    // live gateway node or return a structured tool error.
    let remote = match (&cli.command, picked) {
        (_, Ok(addr)) => addr,
        (Some(Commands::Ops(OpsCommands::Mcp)), Err(err)) => {
            let fallback = remotes.first().copied().unwrap_or(seeds[0]);
            tracing::warn!(
                error = %format!("{err:#}"),
                %fallback,
                "initial gateway discovery failed before MCP initialize; starting stdio server with fallback node"
            );
            fallback
        }
        (_, Err(err)) => return Err(err),
    };
    prod_code_mcp::cluster::set_routing_with_policy(remotes.clone(), cwd_workspace.clone(), policy);
    startup.mark("pick_node");
    startup.report();

    let cmd = cli.command.unwrap_or(Commands::Ops(OpsCommands::Lsp {
        language: None,
        reconnect: false,
        watchdog_secs: 30,
    }));

    let cx = DispatchContext {
        remote,
        remotes: &remotes,
        placement_key: &placement_key,
        cwd_engine,
        lsp_engine,
        cwd_root: cwd_root.as_deref(),
    };

    dispatch(cmd, cx).await
}
