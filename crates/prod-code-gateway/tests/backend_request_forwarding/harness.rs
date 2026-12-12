/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A real gateway process with a fake `gopls`, for the fallback forwarding tests.

use std::{
    collections::VecDeque,
    io::{BufRead, BufReader},
    net::SocketAddr,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::time::timeout;

/// Bound on one exchange with a gateway that is already running.
pub const WATCHDOG: Duration = Duration::from_secs(15);

/// Bound on process start-up: a ceiling for a stalled start, not a performance expectation.
/// The gateway probes the installed engines and prunes its caches before it announces its
/// address, which takes tens of milliseconds on an idle node and far longer on a loaded one. A
/// start that fails outright is reported at once, not at this bound, and a start that stalls is
/// reported with everything the gateway printed.
const STARTUP: Duration = Duration::from_secs(60);

/// Lines of gateway output kept for the failure message.
const KEPT_LINES: usize = 200;

type Output = Arc<Mutex<VecDeque<String>>>;

const FAKE_GOPLS: &str = include_str!("fake_gopls.py");

pub struct Gateway {
    _process: OwnedProcess,
    pub addr: SocketAddr,
    _storage: tempfile::TempDir,
    _home: tempfile::TempDir,
}

struct OwnedProcess {
    child: Child,
    readers: Vec<std::thread::JoinHandle<()>>,
    output: Output,
}

impl OwnedProcess {
    /// What the gateway printed so far, oldest first, for a failure message.
    fn printed(&self) -> String {
        let lines = self.output.lock().map(|l| l.clone()).unwrap_or_default();
        lines.into_iter().collect::<Vec<_>>().join("\n")
    }
}

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        let group = -(self.child.id() as i32);
        // The gateway and every fake server share this private process group.
        // Reap descendants even when the gateway has already exited.
        unsafe {
            libc::kill(group, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        unsafe {
            libc::kill(group, libc::SIGKILL);
        }
        let _ = self.child.wait();
        for reader in self.readers.drain(..) {
            let _ = reader.join();
        }
    }
}

impl Gateway {
    pub fn start(log: &Path) -> Self {
        Self::start_with_path(log, None)
    }

    /// [`Gateway::start`] with `first_on_path` ahead of the inherited `PATH`, so a test can
    /// stand in for a tool the gateway runs while it starts.
    pub fn start_with_path(log: &Path, first_on_path: Option<&Path>) -> Self {
        let storage = tempfile::tempdir().expect("storage directory");
        let home = tempfile::tempdir().expect("fake gopls home");
        let bin = home.path().join(".cargo/bin");
        std::fs::create_dir_all(&bin).expect("fake bin directory");
        let fake = bin.join("gopls");
        std::fs::write(&fake, FAKE_GOPLS).expect("fake gopls");
        let mut permissions = std::fs::metadata(&fake)
            .expect("fake metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&fake, permissions).expect("fake is executable");

        let mut command = Command::new(env!("CARGO_BIN_EXE_prod-code-server"));
        command
            .process_group(0)
            .env("HOME", home.path())
            .env("FAKE_GOPLS_LOG", log)
            .env("PROD_CODE_BIND", "127.0.0.1:0")
            .env("PROD_CODE_STORAGE", storage.path())
            .env("PROD_CODE_PEERS", "")
            .env_remove("RUST_LOG")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(dir) = first_on_path {
            let inherited = std::env::var_os("PATH").unwrap_or_default();
            let path = std::env::join_paths(
                std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&inherited)),
            )
            .expect("PATH with the stand-in first");
            command.env("PATH", path);
        }
        let mut process = OwnedProcess {
            child: command.spawn().expect("gateway starts"),
            readers: Vec::new(),
            output: Output::default(),
        };
        let addr = read_bound_address(&mut process);
        let gateway = Self {
            _process: process,
            addr,
            _storage: storage,
            _home: home,
        };
        gateway.wait_until_listening();
        gateway
    }

    fn wait_until_listening(&self) {
        let deadline = Instant::now() + STARTUP;
        while Instant::now() < deadline {
            if std::net::TcpStream::connect_timeout(&self.addr, Duration::from_millis(100)).is_ok()
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("gateway never listened on {}", self.addr);
    }
}

/// Drains one of the gateway's pipes until it closes, so a full pipe never blocks the gateway,
/// and keeps the last lines for a failure message. `seen` is called with every line.
fn drain(
    pipe: impl std::io::Read + Send + 'static,
    output: Output,
    seen: impl Fn(&str) + Send + 'static,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            seen(&line);
            if let Ok(mut kept) = output.lock() {
                if kept.len() == KEPT_LINES {
                    kept.pop_front();
                }
                kept.push_back(line.trim_end().to_string());
            }
        }
    })
}

fn read_bound_address(process: &mut OwnedProcess) -> SocketAddr {
    let stdout = process.child.stdout.take().expect("gateway stdout");
    let stderr = process.child.stderr.take().expect("gateway stderr");
    let (tx, rx) = std::sync::mpsc::channel();
    let announced = drain(stdout, process.output.clone(), move |line| {
        if let Some(rest) = line.split("listening on ").nth(1)
            && let Ok(addr) = rest.trim().parse()
        {
            let _ = tx.send(addr);
        }
    });
    process.readers.push(announced);
    let errors = drain(stderr, process.output.clone(), |_| {});
    process.readers.push(errors);
    let deadline = Instant::now() + STARTUP;
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(addr) => return addr,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            // The reader ends only when the gateway closed its output without announcing.
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => panic!(
                "gateway closed its output before reporting its bound address\n{}",
                process.printed()
            ),
        }
        if let Ok(Some(status)) = process.child.try_wait() {
            panic!(
                "gateway exited with {status} before reporting its bound address\n{}",
                process.printed()
            );
        }
        assert!(
            Instant::now() < deadline,
            "gateway did not report its bound address within {STARTUP:?}; it printed:\n{}",
            process.printed()
        );
    }
}

pub async fn wait_for_log(log: &Path, predicate: impl Fn(&[serde_json::Value]) -> bool) {
    timeout(WATCHDOG, async {
        loop {
            // A line still being written is incomplete JSON: skip it, the next poll sees it whole.
            let entries = std::fs::read_to_string(log)
                .unwrap_or_default()
                .lines()
                .filter_map(|line| serde_json::from_str(line).ok())
                .collect::<Vec<_>>();
            if predicate(&entries) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fake gopls received every expected reply");
}

pub fn has_reply(
    entries: &[serde_json::Value],
    id: serde_json::Value,
    result: serde_json::Value,
) -> bool {
    entries
        .iter()
        .filter(|entry| entry.get("id") == Some(&id) && entry.get("result") == Some(&result))
        .count()
        == 1
}
