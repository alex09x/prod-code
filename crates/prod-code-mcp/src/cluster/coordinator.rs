/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Local-only coordinator requests. No network discovery and no TCP fallback.

use super::{rendezvous_order, runs_os, selection::status_fits};
use anyhow::{Context, Result, ensure};
use prod_code_protocol::PeerInfo;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    net::SocketAddr,
    path::PathBuf,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    time::timeout,
};

static CONTROL: OnceLock<PathBuf> = OnceLock::new();
const FRESH: Duration = Duration::from_secs(15);

pub fn register(path: PathBuf) -> Result<()> {
    CONTROL
        .set(path)
        .map_err(|_| anyhow::anyhow!("worker coordinator already selected"))
}

#[derive(Serialize, Deserialize)]
struct Request {
    nodes: Vec<SocketAddr>,
    key: String,
    engine: Option<String>,
    os: Option<String>,
    previous: Option<SocketAddr>,
}

#[derive(Default)]
pub struct Router(BTreeMap<SocketAddr, (Instant, PeerInfo)>);

impl Router {
    pub fn update(&mut self, id: SocketAddr, value: Option<PeerInfo>) {
        if let Some(info) = value {
            self.0.insert(id, (Instant::now(), info));
        } else {
            self.0.remove(&id);
        }
    }

    fn select(&self, request: &Request) -> Option<SocketAddr> {
        let engine = request.engine.as_deref();
        let os = request.os.as_deref();
        let name = request.key.split('#').next().unwrap_or_default();
        let mut best = None;
        for addr in rendezvous_order(&request.nodes, &request.key) {
            let Some((seen, peer)) = self.0.get(&addr) else {
                continue;
            };
            let s = &peer.status;
            if seen.elapsed() > FRESH || !peer.alive || !status_fits(s, engine, os) {
                continue;
            }
            let warm = peer
                .workspaces
                .iter()
                .any(|w| w.name == name && engine.is_none_or(|e| e == w.engine));
            let load = s.congestion_score();
            let score = (
                s.host.pressure().is_some(),
                os.is_none() && engine != Some("swift") && runs_os(s, "macos"),
                load >= 0.80,
                !warm,
                request.previous != Some(addr),
                (load * 1000.) as u64,
            );
            if best.is_none_or(|(prior, _)| score < prior) {
                best = Some((score, addr));
            }
        }
        best.map(|(_, addr)| addr)
    }
}

pub async fn answer(
    mut socket: UnixStream,
    router: std::sync::Arc<std::sync::Mutex<Router>>,
) -> Result<()> {
    let len = socket.read_u32().await? as usize;
    ensure!(len <= 65536, "oversized placement request");
    let mut buf = vec![0; len];
    socket.read_exact(&mut buf).await?;
    let request: Request = serde_json::from_slice(&buf)?;
    let choice = router
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .select(&request);
    socket.write_all(&serde_json::to_vec(&choice)?).await?;
    Ok(())
}

pub(crate) async fn choose(
    nodes: &[SocketAddr],
    key: &str,
    engine: Option<&str>,
    os: Option<&str>,
    previous: Option<SocketAddr>,
) -> Result<Option<SocketAddr>> {
    let Some(path) = CONTROL.get() else {
        return Ok(None);
    };
    let data = serde_json::to_vec(&Request {
        nodes: nodes.to_vec(),
        key: key.into(),
        engine: engine.map(str::to_owned),
        os: os.map(str::to_owned),
        previous,
    })?;
    ensure!(
        data.len() <= 65536,
        "too many endpoints or workspace name too long"
    );
    let selected: Option<SocketAddr> = timeout(Duration::from_secs(2), async {
        let mut socket = UnixStream::connect(path)
            .await
            .context("start the coordinator with prod-code node start")?;
        socket.write_all(b"pick").await?;
        socket.write_u32(data.len() as u32).await?;
        socket.write_all(&data).await?;
        let mut reply = Vec::new();
        socket.take(256).read_to_end(&mut reply).await?;
        Ok::<_, anyhow::Error>(serde_json::from_slice(&reply)?)
    })
    .await
    .context("coordinator timeout")??;
    let addr = selected.with_context(|| {
        format!(
            "no fresh registered worker for {}. Check prod-code node list",
            engine.unwrap_or("this request")
        )
    })?;
    ensure!(
        nodes.contains(&addr),
        "coordinator returned an unlisted worker"
    );
    Ok(Some(addr))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coordinator_filters_stale_unlisted_and_incompatible_workers() {
        let mut router = Router::default();
        let a = "127.0.0.1:20000".parse().unwrap();
        let b = "127.0.0.1:20001".parse().unwrap();
        let mut request = Request {
            nodes: vec![a],
            key: "demo#go".into(),
            engine: Some("go".into()),
            os: None,
            previous: Some(b),
        };
        let mut peer = PeerInfo {
            addr: "untrusted-address".into(),
            status: Default::default(),
            alive: true,
            last_seen_secs: 0,
            workspaces: vec![],
        };
        peer.status.detected_engines = vec!["go (gopls)".into()];
        router.update(b, Some(peer.clone()));
        assert_eq!(router.select(&request), None);
        router.update(a, Some(peer.clone()));
        request.nodes.push(b);
        assert_eq!(router.select(&request), Some(b));
        peer.workspaces
            .push(prod_code_protocol::LoadedWorkspaceInfo {
                name: "demo".into(),
                engine: "go".into(),
                sessions: 1,
            });
        router.update(a, Some(peer));
        assert_eq!(router.select(&request), Some(a));
        router.0.get_mut(&a).unwrap().0 -= FRESH + Duration::from_secs(1);
        assert_eq!(router.select(&request), Some(b));
        router.update(b, None);
        assert_eq!(router.select(&request), None);
        request.engine = Some("swift".into());
        router.0.get_mut(&a).unwrap().0 = Instant::now();
        assert_eq!(router.select(&request), None);
    }
}
