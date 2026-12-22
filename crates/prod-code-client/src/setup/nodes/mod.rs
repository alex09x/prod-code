/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Per-user registry. Endpoint numbers are stable routing IDs, never TCP listeners.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    net::SocketAddr,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
};

mod clients;
mod startup;
mod supervisor;

#[derive(Debug, clap::Subcommand)]
pub enum Action {
    /// Register an existing SSH gateway or start an opt-in local worker.
    Add {
        #[arg(long, required_unless_present = "ssh", conflicts_with = "ssh")]
        local: bool,
        #[arg(long)]
        ssh: Option<String>,
        /// Engine allowlist for the local worker, for example swift or go,rust.
        #[arg(long, requires = "local", value_delimiter = ',')]
        engines: Vec<String>,
        /// Loopback port of the existing SSH host's gateway.
        #[arg(long, default_value_t=9400, value_parser=clap::value_parser!(u16).range(1..))]
        port: u16,
        /// Forward to an absolute private socket on the SSH host, including a Docker worker.
        #[arg(long, requires = "ssh", conflicts_with = "port")]
        remote_socket: Option<String>,
    },
    /// Print the cached health of all workers.
    List,
    /// Print a client configuration preview. Does not edit settings.
    Config {
        #[arg(value_parser=["codex","claude","qwen","antigravity","vscode","zed"])]
        client: String,
        #[arg(long)]
        node: String,
        #[arg(long, default_value = "rust")]
        language: String,
    },
    /// Remove a registered worker without deleting project data.
    Remove { name: String },
    /// Start the coordinator in the background.
    Start,
    /// Run the coordinator in the foreground.
    Serve,
    /// Stop the coordinator and its managed children.
    Stop,
    /// Restart the coordinator and its registered workers.
    Restart,
    /// Configure per-user login startup. No admin privileges needed.
    Autostart {
        #[arg(value_parser=["enable","disable","status"])]
        mode: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Worker {
    id: u16,
    name: String,
    ssh: Option<String>,
    port: u16,
    engines: Vec<String>,
    #[serde(default)]
    remote_socket: Option<String>,
}

impl Worker {
    fn address(&self) -> SocketAddr {
        ([127, 0, 0, 1], self.id).into()
    }
    fn socket(&self, root: &Path) -> PathBuf {
        root.join(format!("{}.sock", self.id))
    }
}

fn root() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("HOME").context("HOME is required")?)
            .join(".prod-code/nodes"),
    )
}

fn read(dir: &Path) -> Result<Vec<Worker>> {
    let bytes = match fs::read(dir.join("workers.json")) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let workers: Vec<Worker> = serde_json::from_slice(&bytes)?;
    for w in &workers {
        match &w.ssh {
            Some(s) => ensure!(
                valid_alias(s) && s == &w.name && s != "local",
                "invalid SSH worker"
            ),
            None => ensure!(w.name == "local", "invalid local worker"),
        }
    }
    Ok(workers)
}

fn valid_alias(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c))
}

fn valid_socket(path: &str) -> bool {
    path.starts_with('/')
        && path.len() < 104
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._".contains(&b))
}

/// The registered workers that a comma-separated `--remote` names, by name or by the address
/// `node list` shows. `None` when an item is anything else: those endpoints are dialed directly.
fn named(workers: &[Worker], spec: &str) -> Option<Vec<Worker>> {
    let items = spec.split(',').map(str::trim).filter(|s| !s.is_empty());
    let found: Vec<Worker> = items
        .map(|item| {
            workers
                .iter()
                .find(|w| w.name == item || w.address().to_string() == item)
                .cloned()
        })
        .collect::<Option<_>>()?;
    (!found.is_empty()).then_some(found)
}

/// Routes this process through the coordinator and returns the workers it may use. `remote` is
/// an endpoint list given by the user: it is routed when every item names a registered worker,
/// or when `pin` names one and `remote_typed` is false, as the environment is only a default.
pub(super) fn routes(
    remote: Option<&str>,
    remote_typed: bool,
    pin: Option<&str>,
) -> Result<Option<String>> {
    if std::env::var_os("HOME").is_none() {
        return Ok(None);
    }
    let dir = root()?;
    let mut workers = match read(&dir) {
        // A direct endpoint does not need the registry.
        Err(_) if remote.is_some() => return Ok(None),
        other => other?,
    };
    prod_code_mcp::cluster::name_workers(
        workers
            .iter()
            .map(|w| (w.name.clone(), w.address()))
            .collect(),
    );
    match remote.map(|spec| named(&workers, spec)) {
        Some(Some(chosen)) => workers = chosen,
        Some(None) if remote_typed || pin.and_then(|p| named(&workers, p)).is_none() => {
            return Ok(None);
        }
        Some(None) => {}
        None => {
            if let Ok(name) = std::env::var("PROD_CODE_NODE") {
                workers.retain(|w| w.name == name);
                ensure!(!workers.is_empty(), "unknown registered worker {name}");
            }
        }
    }
    if workers.is_empty() {
        return Ok(None);
    }
    ensure!(
        dir.join("control.sock").exists(),
        "coordinator stopped. Run prod-code node start"
    );
    let routes: BTreeMap<_, _> = workers
        .iter()
        .map(|w| (w.address(), w.socket(&dir)))
        .collect();
    let endpoints = routes
        .keys()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    prod_code_mcp::cluster::coordinator::register(dir.join("control.sock"))?;
    prod_code_protocol::transport::install_worker_routes(routes);
    Ok(Some(endpoints))
}

fn save(dir: &Path, workers: &[Worker]) -> Result<()> {
    let tmp = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(tmp.as_file(), workers)?;
    tmp.persist(dir.join("workers.json"))?;
    Ok(())
}

/// The longest path of a Unix socket, in bytes: `sun_path` without its closing NUL.
const SOCKET_PATH_MAX: usize = if cfg!(target_os = "linux") { 107 } else { 103 };

/// Refuses a `HOME` too long for the coordinator's socket. The system rejects such a path when
/// the coordinator is already in the background, and only its log said so.
fn room_for_sockets(dir: &Path) -> Result<()> {
    let socket = dir.join("control.sock");
    let length = socket.as_os_str().len();
    ensure!(
        length <= SOCKET_PATH_MAX,
        "HOME is too long for a Unix socket: {} has {length} bytes and the system takes at most \
         {SOCKET_PATH_MAX}. Run prod-code with a shorter HOME, such as a symbolic link to this one",
        socket.display()
    );
    Ok(())
}

pub async fn run(action: &Action) -> Result<()> {
    let dir = root()?;
    if let Action::Config {
        client,
        node,
        language,
    } = action
    {
        return clients::preview(client, node, language, &read(&dir)?);
    }
    if matches!(
        action,
        Action::Add { .. } | Action::Start | Action::Serve | Action::Restart
    ) {
        room_for_sockets(&dir)?;
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    let info = fs::symlink_metadata(&dir)?;
    ensure!(
        info.is_dir() && info.permissions().mode() & 0o077 == 0,
        "worker registry must be a private directory (0700)"
    );
    if matches!(action, Action::Serve) {
        return supervisor::serve(&dir).await;
    }
    let lock = fs::File::create(dir.join("edit.lock"))?;
    lock.try_lock()
        .context("another node command is updating the registry")?;
    let mut workers = read(&dir)?;
    match action {
        Action::Add {
            local,
            ssh,
            engines,
            port,
            remote_socket,
        } => {
            let name = ssh.as_deref().unwrap_or("local");
            ensure!(
                *local || (valid_alias(name) && name != "local"),
                "supply one SSH alias other than local"
            );
            ensure!(
                engines.iter().all(|e| !e.trim().is_empty()),
                "empty engine name"
            );
            let id = if let Some(w) = workers.iter().find(|w| w.name == name) {
                w.id
            } else {
                let next =
                    fs::read_to_string(dir.join("next")).map_or(Ok(20000u16), |s| s.parse())?;
                fs::write(
                    dir.join("next"),
                    next.checked_add(1)
                        .context("worker ID space exhausted")?
                        .to_string(),
                )?;
                next
            };
            ensure!(
                remote_socket.as_deref().is_none_or(valid_socket),
                "invalid remote socket path"
            );
            let new = Worker {
                id,
                name: name.to_owned(),
                ssh: ssh.clone(),
                port: *port,
                engines: engines.clone(),
                remote_socket: remote_socket.clone(),
            };
            workers.retain(|w| w.name != name);
            workers.push(new.clone());
            save(&dir, &workers)?;
            supervisor::start(&dir).await?;
            println!(
                "Registered {name} ({}) · check readiness with prod-code node list",
                new.address()
            );
        }
        Action::Remove { name } => {
            let n = workers.len();
            workers.retain(|w| &w.name != name);
            ensure!(workers.len() != n, "no such worker");
            save(&dir, &workers)?;
        }
        Action::Start => supervisor::start(&dir).await?,
        Action::Stop => supervisor::stop(&dir).await?,
        Action::Restart => {
            if supervisor::running(&dir).await {
                supervisor::stop(&dir).await?;
            }
            supervisor::start(&dir).await?;
        }
        Action::Autostart { mode } => startup::configure(mode)?,
        Action::List => {
            if workers.is_empty() {
                crate::commands::output_line!("No registered workers");
                return Ok(());
            }
            let online = supervisor::running(&dir).await;
            let example = workers[0].name.clone();
            for worker in workers {
                let status = if online {
                    let path = dir.join(format!("{}.status", worker.id));
                    let age = path
                        .metadata()
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok());
                    match age {
                        Some(age) if age.as_secs() > 15 => {
                            format!("stale ({}s ago)", age.as_secs())
                        }
                        Some(age) => format!(
                            "{} · {}s ago",
                            fs::read_to_string(path).unwrap_or_default(),
                            age.as_secs()
                        ),
                        None => "starting".into(),
                    }
                } else {
                    "coordinator stopped".into()
                };
                crate::commands::output_line!(
                    "{} {} {} {}",
                    worker.name,
                    worker.address(),
                    if worker.ssh.is_some() { "ssh" } else { "unix" },
                    status
                );
            }
            // On stderr: scripts read the list. The addresses look like endpoints but no
            // process listens on them (#2357).
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr(),
                "Select one by name or address: prod-code exec --pin-node {example} -- hostname\nThe addresses are routing IDs inside prod-code, not open ports."
            );
        }
        Action::Serve => bail!("already serving"),
        Action::Config { .. } => unreachable!("preview returned before registry edits"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_names_workers_only_when_every_item_is_one() {
        let worker = |id, name: &str| Worker {
            id,
            name: name.into(),
            ssh: Some(name.into()),
            port: 9400,
            engines: vec![],
            remote_socket: None,
        };
        let all = [worker(20000, "alpha"), worker(20001, "beta")];
        let ids = |spec| named(&all, spec).map(|w| w.iter().map(|w| w.id).collect::<Vec<_>>());
        assert_eq!(ids("beta"), Some(vec![20001]));
        assert_eq!(ids("127.0.0.1:20000"), Some(vec![20000]));
        assert_eq!(ids(" beta , 127.0.0.1:20000,"), Some(vec![20001, 20000]));
        for direct in [
            "",
            "gamma",
            "beta:9400",
            "127.0.0.1:9400",
            "beta,127.0.0.1:9400",
        ] {
            assert_eq!(ids(direct), None, "{direct}");
        }
    }
}
