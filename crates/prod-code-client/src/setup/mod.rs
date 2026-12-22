/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! SSH foreground trials. No checkout discovery or permanent service changes.

use crate::{Cli, Commands, OpsCommands, doctor};
use anyhow::{Context, Result, bail, ensure};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    time::timeout,
};

#[derive(clap::Args, Debug)]
pub struct Trial {
    /// Existing SSH config alias with a known host key and noninteractive login.
    #[arg(long)]
    ssh: String,
    /// Loopback port on the laptop. Omit for a free port.
    #[arg(long, value_parser=clap::value_parser!(u16).range(1..))]
    local_port: Option<u16>,
    /// Loopback port on the gateway. Choose another if it is already in use.
    #[arg(long, default_value_t=19400, value_parser=clap::value_parser!(u16).range(1..))]
    gateway_port: u16,
    /// Existing absolute directory on the SSH host for a private temporary workspace.
    #[arg(long)]
    storage: Option<String>,
    /// Verify navigation and tests in a disposable project.
    #[arg(long, value_parser = ["go", "rust"])]
    language: Option<String>,
    /// Print the plan without opening a connection.
    #[arg(long)]
    dry_run: bool,
}

#[cfg(unix)]
pub mod nodes;

pub async fn early(cli: &mut Cli, explicit: &mut bool) -> Option<Result<()>> {
    #[cfg(unix)]
    if let Some(Commands::Ops(OpsCommands::Node { action })) = cli.command.as_ref() {
        return Some(nodes::run(action).await);
    }
    #[cfg(unix)]
    if !matches!(
        cli.command,
        Some(Commands::Ops(
            OpsCommands::Doctor { .. } | OpsCommands::Setup(_)
        ))
    ) {
        // PROD_CODE_NODE overrides PROD_CODE_REMOTE, but not a typed --remote.
        let given = *explicit
            || (std::env::var_os("PROD_CODE_REMOTE").is_some()
                && std::env::var_os("PROD_CODE_NODE").is_none());
        let remote = given.then_some(cli.remote.as_str());
        match nodes::routes(remote, *explicit, cli.pin_node.as_deref()) {
            Ok(Some(addresses)) => {
                cli.remote = addresses;
                *explicit = true;
            }
            Ok(None) => {}
            Err(error) => return Some(Err(error)),
        }
    }
    match cli.command.as_ref()? {
        Commands::Ops(OpsCommands::Doctor { language }) => {
            Some(doctor::run(cli, *explicit, language.as_deref()).await)
        }
        Commands::Ops(OpsCommands::Setup(options)) => Some(options.run().await),
        _ => None,
    }
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

impl Trial {
    async fn run(&self) -> Result<()> {
        ensure!(
            self.ssh.starts_with(|c: char| c.is_ascii_alphanumeric())
                && self
                    .ssh
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c)),
            "supply one SSH config alias such as build-box"
        );
        let version = env!("CARGO_PKG_VERSION");
        if let Some(path) = &self.storage {
            ensure!(
                path.starts_with('/') && !path.chars().any(char::is_control),
                "--storage requires an absolute path on the SSH host"
            );
            println!("Temporary workspace under {path}");
        }
        let remote = self.gateway_port;
        println!(
            "{}: install verified gateway {version} in user trial storage and forward its loopback port {remote}. The gateway runs commands as the SSH user.",
            self.ssh
        );
        if self.dry_run {
            return Ok(());
        }
        let listener = std::net::TcpListener::bind(("127.0.0.1", self.local_port.unwrap_or(0)))
            .context("local port unavailable. Choose another --local-port")?;
        let local = listener.local_addr()?.to_string();
        let script = format!(
            "python3 -u -c {} {remote} {version} {} {} {}",
            quote(include_str!("trial.py")),
            quote(self.language.as_deref().unwrap_or("")),
            quote(include_str!("../../../../scripts/packaging/install.sh")),
            quote(self.storage.as_deref().unwrap_or(""))
        );
        let mut command = Command::new("ssh");
        command
            .args([
                "-T",
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oControlMaster=no",
                "-oControlPath=none",
                "-oConnectTimeout=10",
                "-oServerAliveInterval=10",
                "-oServerAliveCountMax=2",
                "-oExitOnForwardFailure=yes",
                "-L",
                &format!("{local}:127.0.0.1:{remote}"),
                &self.ssh,
                &script,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        drop(listener);
        let mut child = command.spawn().context("install the OpenSSH client")?;
        let input = child.stdin.take().context("SSH input unavailable")?;
        let mut lines =
            BufReader::new(child.stdout.take().context("SSH output unavailable")?).lines();
        let trial = async {
            let pid = timeout(Duration::from_secs(215),async {
                while let Some(line) = lines.next_line().await? {
                    if let Some(pid) = line.strip_prefix("PROD_CODE_READY ") {
                        return pid.parse::<u32>().context("invalid gateway PID");
                    }
                }
                bail!("SSH ended before startup. Check the alias, known host key, Python 3 and port availability")
            }).await.context("gateway startup timed out")??;
            doctor::probe(&local, self.language.as_deref(), Some(pid)).await?;
            println!(
                "Ready. Keep this terminal open. Ctrl-C stops the trial.\nexport PROD_CODE_REMOTE={local}\nexport PROD_CODE_PIN_NODE=remote"
            );
            let status = child.wait().await?;
            bail!("SSH trial ended ({status}). Run setup again to reconnect")
        };
        let result = tokio::select! {
            result = trial => result,
            signal = tokio::signal::ctrl_c() => signal.context("cannot wait for interrupt"),
        };
        drop(input);
        if timeout(Duration::from_secs(8), child.wait()).await.is_err() {
            child.kill().await?;
        }
        result
    }
}
