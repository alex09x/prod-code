/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The source-built gateway process the lifecycle tests talk to, and what it takes to know that
//! the process answering on an address is the one that was started for it.

use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{ProdCodeCodec, StatusResponse, WireMessage};
use std::fs::File;
use std::io;
use std::net::{SocketAddr, TcpListener as StdTcpListener};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio_util::codec::Framed;

pub(crate) const SERVER: &str = env!("CARGO_BIN_EXE_prod-code-server");
pub(crate) const START_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Addresses tried for one gateway before giving up. An address is only ever lost to another
/// process that was handed the same free port, so a second one is enough in practice.
const START_ATTEMPTS: usize = 5;
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);

/// Whether a gateway log says the process stopped because its address was already bound.
fn bind_was_lost(log: &str) -> bool {
    log.to_ascii_lowercase().contains("address already in use")
}

pub(crate) struct OwnedProcessGroup {
    id: i32,
    retired: bool,
}

impl OwnedProcessGroup {
    pub(crate) fn for_child(child: &Child) -> Self {
        Self {
            id: i32::try_from(child.id()).expect("pid fits i32"),
            retired: false,
        }
    }

    fn signal(&self, signal: i32) -> io::Result<()> {
        // Every helper enters a new group before spawn returns, so a negative id is bounded to
        // exactly the gateway (or controlled fixture parent) and its descendants.
        let result = unsafe { libc::kill(-self.id, signal) };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            Ok(())
        } else {
            Err(error)
        }
    }

    fn retire(&mut self) -> io::Result<()> {
        if self.retired {
            return Ok(());
        }
        self.signal(libc::SIGKILL)?;
        self.retired = true;
        Ok(())
    }
}

/// Why a spawned gateway is not ready.
#[derive(Debug)]
pub(crate) enum Unready {
    /// Another process answers on the address; the spawned gateway lost it (or will).
    AddressTaken {
        answered_by: u32,
    },
    /// The spawned gateway exited because binding its address failed: another process holds the
    /// address and has not answered a status request (yet).
    AddressInUse,
    /// The spawned gateway exited before it answered, for any other reason.
    Exited(String),
    TimedOut,
}

pub(crate) struct Gateway {
    pub(crate) child: Child,
    pub(crate) group: OwnedProcessGroup,
    pub(crate) addr: SocketAddr,
    pub(crate) log: PathBuf,
}

impl Gateway {
    pub(crate) async fn start(
        storage: &Path,
        shadow_root: Option<&Path>,
        fixture: &Path,
        tag: &str,
    ) -> Self {
        Self::start_on(unused_addr, storage, shadow_root, fixture, tag).await
    }

    /// Starts a gateway on the address `next_addr` gives, asking again for another one when the
    /// address turns out to be answered by a different process.
    pub(crate) async fn start_on(
        mut next_addr: impl FnMut() -> SocketAddr,
        storage: &Path,
        shadow_root: Option<&Path>,
        fixture: &Path,
        tag: &str,
    ) -> Self {
        for _ in 0..START_ATTEMPTS {
            let mut gateway = Self::spawn_at(next_addr(), storage, shadow_root, fixture, tag);
            match gateway.wait_ready(Instant::now() + START_TIMEOUT).await {
                Ok(()) => return gateway,
                Err(Unready::AddressTaken { answered_by }) => {
                    eprintln!(
                        "gateway {tag}: {} is answered by process {answered_by}; trying another",
                        gateway.addr
                    );
                }
                Err(Unready::AddressInUse) => {
                    eprintln!(
                        "gateway {tag}: {} could not be bound; trying another",
                        gateway.addr
                    );
                }
                Err(Unready::Exited(why)) => panic!("gateway {tag} exited before readiness: {why}"),
                Err(Unready::TimedOut) => panic!("gateway {tag} readiness timed out"),
            }
        }
        panic!("gateway {tag} found no free address in {START_ATTEMPTS} attempts");
    }

    /// Waits until the spawned gateway itself answers a status request. The port was reserved
    /// by binding and dropping it, so any other process may have been given it meanwhile; an
    /// answer from a different process id is not this gateway being ready, and a request sent
    /// there would run in that other gateway's shadow root.
    pub(crate) async fn wait_ready(&mut self, deadline: Instant) -> Result<(), Unready> {
        loop {
            // One probe is short: a process that holds the port without answering must not use
            // up the whole deadline before the spawned gateway's own exit is looked at.
            let probe_deadline = deadline.min(Instant::now() + PROBE_TIMEOUT);
            match status_query(self.addr, probe_deadline).await {
                Ok(status) if status.server_pid == self.child.id() => return Ok(()),
                Ok(status) => {
                    return Err(Unready::AddressTaken {
                        answered_by: status.server_pid,
                    });
                }
                Err(_) => {}
            }
            if let Some(status) = self.child.try_wait().expect("inspect gateway") {
                let log = std::fs::read_to_string(&self.log).unwrap_or_default();
                if !status.success() && bind_was_lost(&log) {
                    // The other process holds the address but has not answered yet, so there
                    // was nobody to compare process ids with: the bind failure is the proof.
                    return Err(Unready::AddressInUse);
                }
                return Err(Unready::Exited(format!("{status}: {log}")));
            }
            if Instant::now() >= deadline {
                return Err(Unready::TimedOut);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub(crate) fn spawn(
        storage: &Path,
        shadow_root: Option<&Path>,
        fixture: &Path,
        tag: &str,
    ) -> Self {
        Self::spawn_at(unused_addr(), storage, shadow_root, fixture, tag)
    }

    pub(crate) fn spawn_at(
        addr: SocketAddr,
        storage: &Path,
        shadow_root: Option<&Path>,
        fixture: &Path,
        tag: &str,
    ) -> Self {
        let log = fixture.join(format!("{tag}.log"));
        let stderr = File::create(&log).expect("create gateway log");
        let mut command = Command::new(SERVER);
        command
            .arg("--bind")
            .arg(addr.to_string())
            .arg("--advertise")
            .arg(addr.to_string())
            .arg("--storage")
            .arg(storage)
            .arg("--idle-evict-secs")
            .arg("0")
            .arg("--prune-worktree-days")
            .arg("0")
            .arg("--prune-below-free-percent")
            .arg("0")
            .arg("--engines")
            .arg("rust")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr));
        if let Some(root) = shadow_root {
            command.arg("--shadow-dir").arg(root);
        }
        for variable in [
            "PROD_CODE_BIND",
            "PROD_CODE_STORAGE",
            "PROD_CODE_SHADOW_DIR",
            "PROD_CODE_PEERS",
            "PROD_CODE_ADVERTISE",
            "PROD_CODE_AUTH_TOKEN",
            "PROD_CODE_AUTH_TOKEN_FILE",
            "PROD_CODE_ENGINES",
        ] {
            command.env_remove(variable);
        }
        command.process_group(0);
        let child = command.spawn().expect("spawn source-built private gateway");
        let group = OwnedProcessGroup::for_child(&child);
        Self {
            child,
            group,
            addr,
            log,
        }
    }

    pub(crate) async fn stop(&mut self) {
        let mut status = self.child.try_wait().expect("inspect gateway");
        if status.is_none() {
            self.group
                .signal(libc::SIGTERM)
                .expect("signal owned gateway process group");
            let deadline = Instant::now() + Duration::from_secs(10);
            while status.is_none() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(25)).await;
                status = self.child.try_wait().expect("inspect gateway");
            }
        }

        // A successful leader can leave descendants behind. Retire the exact group once,
        // independently of leader status, before the final wait.
        self.group
            .retire()
            .expect("force-cleanup owned gateway process group");
        let status = match status {
            Some(status) => status,
            None => self.child.wait().expect("reap gateway"),
        };
        assert!(status.success(), "gateway stopped with {status}");
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let cleanup = self.group.retire();
        let _ = self.child.wait();
        if let Err(error) = cleanup {
            if std::thread::panicking() {
                eprintln!("failed to force-clean owned gateway process group: {error}");
            } else {
                panic!("failed to force-clean owned gateway process group: {error}");
            }
        }
    }
}

pub(crate) fn unused_addr() -> SocketAddr {
    let listener = StdTcpListener::bind("127.0.0.1:0").expect("reserve test port");
    listener.local_addr().expect("test port address")
}

pub(crate) async fn status_query(
    addr: SocketAddr,
    deadline: Instant,
) -> Result<StatusResponse, String> {
    tokio::time::timeout_at(deadline.into(), async {
        let stream = TcpStream::connect(addr)
            .await
            .map_err(|err| err.to_string())?;
        let mut framed = Framed::new(stream, ProdCodeCodec::new());
        framed
            .send(WireMessage::StatusRequest)
            .await
            .map_err(|err| err.to_string())?;
        let message = framed
            .next()
            .await
            .ok_or_else(|| "gateway closed before status".to_string())?
            .map_err(|err| err.to_string())?;
        match message {
            WireMessage::StatusResponse(status) => Ok(status),
            other => Err(format!("unexpected status response: {other:?}")),
        }
    })
    .await
    .map_err(|_| "status flow timed out".to_string())?
}

pub(crate) async fn wait_for_failure(mut gateway: Gateway) -> String {
    let deadline = Instant::now() + START_TIMEOUT;
    let status = loop {
        if let Some(status) = gateway.child.try_wait().expect("inspect refused gateway") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "second gateway did not refuse shared ownership"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    };
    assert!(
        !status.success(),
        "shared-root gateway unexpectedly started"
    );
    std::fs::read_to_string(&gateway.log).unwrap_or_default()
}
