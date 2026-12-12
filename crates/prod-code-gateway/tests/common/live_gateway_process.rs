/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A real gateway server process for live tests, stopped with its whole process group
//! (and so with every language server it started) when the value is dropped.

use std::io::{Read, Seek};
use std::net::SocketAddr;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct LiveGateway {
    child: Child,
    group: i32,
    pub addr: SocketAddr,
    _storage: tempfile::TempDir,
}

impl LiveGateway {
    /// Starts the server binary at `binary` on a loopback port and waits until it reports
    /// the address it is listening on.
    pub fn start(binary: &str, prefix: &str, deadline: Instant) -> Self {
        let storage = tempfile::Builder::new()
            .prefix(prefix)
            .tempdir()
            .expect("gateway storage");
        let mut stdout = tempfile::tempfile().expect("gateway stdout file");
        let child = Command::new(binary)
            .env("PROD_CODE_STORAGE", storage.path())
            .env("PROD_CODE_SHADOW_ROOT", storage.path().join("owned-shadow"))
            .env("PROD_CODE_PEERS", "")
            .env(
                "PROD_CODE_BIND",
                format!("{}:0", std::net::Ipv4Addr::LOCALHOST),
            )
            .env_remove("RUST_LOG")
            .stdout(Stdio::from(stdout.try_clone().expect("clone stdout file")))
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("gateway starts");
        let group = -(child.id() as i32);
        let mut gateway = Self {
            child,
            group,
            addr: SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0)),
            _storage: storage,
        };
        let mut output = String::new();
        loop {
            stdout.rewind().expect("rewind gateway stdout");
            output.clear();
            stdout.read_to_string(&mut output).expect("read stdout");
            let bound = output.lines().find_map(|line| {
                line.split("listening on ")
                    .nth(1)
                    .and_then(|value| value.trim().parse().ok())
            });
            if let Some(addr) = bound {
                gateway.addr = addr;
                return gateway;
            }
            if gateway.child.try_wait().expect("inspect gateway").is_some() {
                panic!("gateway exited before readiness: {output}");
            }
            assert!(
                Instant::now() < deadline,
                "gateway not ready before deadline: {output}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn reaped_within(&mut self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        while Instant::now() < until {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }
}

impl Drop for LiveGateway {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.group, libc::SIGTERM);
        }
        let reaped = self.reaped_within(Duration::from_secs(2));
        unsafe {
            libc::kill(self.group, libc::SIGKILL);
        }
        if !reaped {
            let _ = self.child.wait();
        }
    }
}
