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

use super::{node_status, rendezvous_order, runs_os, selection::status_fits};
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
    let Some(addr) = selected else {
        return ask_workers(nodes, key, engine, os).await.map(Some);
    };
    ensure!(
        nodes.contains(&addr),
        "coordinator returned an unlisted worker"
    );
    Ok(Some(addr))
}

/// Asks the listed workers themselves when the coordinator knows none that fits. It polls them
/// every few seconds, so one that has just restarted answers before the coordinator lists it
/// (#2326).
async fn ask_workers(
    nodes: &[SocketAddr],
    key: &str,
    engine: Option<&str>,
    os: Option<&str>,
) -> Result<SocketAddr> {
    let order = rendezvous_order(nodes, key);
    let answers = futures_util::future::join_all(order.iter().map(|addr| node_status(*addr))).await;
    let answered = answers.iter().filter(|a| a.is_ok()).count();
    let wanted = engine.unwrap_or("this request");
    order
        .iter()
        .zip(&answers)
        .filter_map(|(addr, answer)| Some((addr, answer.as_ref().ok()?)))
        .filter(|(_, status)| status_fits(status, engine, os))
        .min_by_key(|(_, s)| {
            (
                s.host.pressure().is_some(),
                os.is_none() && engine != Some("swift") && runs_os(s, "macos"),
                (s.congestion_score() * 1000.) as u64,
            )
        })
        .map(|(addr, _)| *addr)
        .with_context(|| match answered {
            0 => format!(
                "none of the {} registered worker(s) answers for {wanted}. If one is restarting, retry in a few seconds; otherwise check prod-code node list",
                nodes.len()
            ),
            _ => format!(
                "{answered} of {} registered worker(s) answered and none can serve {wanted}{}. Check prod-code node list",
                nodes.len(),
                os.map(|os| format!(" on {os}")).unwrap_or_default()
            ),
        })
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

    async fn worker(engine: &'static str) -> (SocketAddr, tokio::task::JoinHandle<()>) {
        use futures_util::{SinkExt, StreamExt};
        use prod_code_protocol::{ProdCodeCodec, StatusResponse, WireMessage};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let mut framed = tokio_util::codec::Framed::new(socket, ProdCodeCodec::new());
                if let Some(Ok(WireMessage::StatusRequest)) = framed.next().await {
                    let status = StatusResponse {
                        detected_engines: vec![engine.into()],
                        ..Default::default()
                    };
                    let _ = framed.send(WireMessage::StatusResponse(status)).await;
                }
            }
        });
        (addr, task)
    }

    /// #2326: the coordinator does not list a worker yet that answers a direct request.
    #[tokio::test]
    async fn a_worker_the_coordinator_does_not_list_yet_is_asked_itself() {
        let (go, _go_task) = worker("go (gopls)").await;
        let (rust, _rust_task) = worker("rust (ridx)").await;
        let both = [go, rust];
        let asked = |engine| async move { ask_workers(&both, "demo", engine, None).await };
        assert_eq!(asked(Some("rust")).await.unwrap(), rust);
        assert_eq!(asked(Some("go")).await.unwrap(), go);
        let err = asked(Some("swift")).await.unwrap_err().to_string();
        assert!(
            err.contains("2 of 2 registered worker(s) answered"),
            "{err}"
        );
        assert!(err.contains("none can serve swift"), "{err}");

        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gone = closed.local_addr().unwrap();
        drop(closed);
        let err = ask_workers(&[gone], "demo", None, None).await.unwrap_err();
        assert!(err.to_string().contains("retry in a few seconds"), "{err}");
    }
}
