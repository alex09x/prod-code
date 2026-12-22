/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;
use crate::cluster::{Endpoint, NodePolicy, PinMode, with_root_policy};
use prod_code_protocol::StatusResponse;

fn refused() -> WireMessage {
    WireMessage::ExecExit(ExecExit {
        exit_code: None,
        duration_ms: 0,
        server_workspace_root: "/srv/ws".into(),
        timed_out: false,
        error: Some("refused: node builder has only 42.3 GB free on /srv (95% full)".into()),
        usage: None,
        platform: Some("linux x86_64".into()),
    })
}

async fn ready_peer() -> (SocketAddr, JoinHandle<WireMessage>) {
    let (backend, task) = gateway(vec![exit(0)], End::Close).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let peer = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let mut framed = Framed::new(socket, ProdCodeCodec::new());
        assert!(matches!(
            framed.next().await,
            Some(Ok(WireMessage::StatusRequest))
        ));
        let status = StatusResponse {
            server_pid: 1,
            uptime_seconds: 1,
            active_sessions: 0,
            loaded_workspaces: 0,
            detected_engines: vec!["rust".into()],
            memory_rss_bytes: None,
            total_queries: 0,
            active_queries: 0,
            load_average_millis: Some(0),
            cpu_count: Some(4),
            platform: Some("linux aarch64".into()),
            running_commands: Vec::new(),
            host: Default::default(),
            version: None,
            git_commit: None,
            workspace_indexes: Vec::new(),
        };
        framed
            .send(WireMessage::StatusResponse(status))
            .await
            .unwrap();
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut upstream = tokio::net::TcpStream::connect(backend).await.unwrap();
        let _ = tokio::io::copy_bidirectional(&mut socket, &mut upstream).await;
    });
    (peer, task)
}

fn listed(full: SocketAddr, peer: SocketAddr) -> NodePolicy {
    NodePolicy {
        mode: PinMode::Listed,
        endpoints: vec![Endpoint {
            name: "test".into(),
            addrs: vec![full, peer],
        }],
        source: "--remote".into(),
    }
}

#[tokio::test]
async fn disk_refusal_before_start_resyncs_on_a_listed_peer() {
    let root = tempfile::tempdir().unwrap();
    let (full, first) = gateway(vec![refused()], End::Close).await;
    let (peer, second) = ready_peer().await;
    let policy = listed(full, peer);
    let run = run_remote(
        full,
        root.path(),
        None,
        vec!["mitts".into(), "test".into()],
        vec![],
        20,
        false,
        |_, _| {},
    );
    let outcome = with_root_policy(root.path(), policy, run)
        .await
        .unwrap_or_else(|error| {
            panic!("resync failed; listed peer {peer}, full gateway {full}: {error:?}")
        });
    assert_eq!(outcome.exit.exit_code, Some(0), "{:?}", outcome.exit);
    assert_eq!(outcome.executor.node, peer.to_string());
    assert_eq!(first.await.unwrap(), second.await.unwrap());
}

#[tokio::test]
async fn disk_refusals_with_and_without_storage_paths_are_actionable() {
    for message in [
        "refused: node has only 43.8 GB free (95% full)",
        "refused: node builder has only 21.9 GB free on /srv/workspaces/app (98% full)",
    ] {
        let root = tempfile::tempdir().unwrap();
        let WireMessage::ExecExit(mut response) = refused() else {
            unreachable!()
        };
        response.error = Some(message.into());
        let (full, first) = gateway(vec![WireMessage::ExecExit(response)], End::Close).await;
        let run = run_remote(
            full,
            root.path(),
            None,
            vec!["mitts".into(), "fmt".into()],
            vec![],
            20,
            false,
            |_, _| {},
        );
        let result = with_root_policy(root.path(), listed(full, full), run)
            .await
            .unwrap_or_else(|error| {
                panic!("run failed for gateway {full}, message {message:?}: {error:?}")
            });
        let error = result
            .exit
            .error
            .clone()
            .unwrap_or_else(|| panic!("no refusal error for {message:?}: {:?}", result.exit));
        assert!(
            error.starts_with(message) && error.contains("prod-code cluster"),
            "expected refusal starting with {message:?} and mentioning `prod-code cluster`, got {error:?}"
        );
        first.await.unwrap();
    }
}

#[tokio::test]
async fn no_retry_after_output_or_an_ordinary_failure() {
    for script in [vec![chunk(true, Some("started")), refused()], vec![exit(1)]] {
        let root = tempfile::tempdir().unwrap();
        let (full, first) = gateway(script, End::Close).await;
        let (peer, second) = ready_peer().await;
        let run = run_remote(
            full,
            root.path(),
            None,
            vec!["format".into()],
            vec![],
            20,
            true,
            |_, _| {},
        );
        let result = with_root_policy(root.path(), listed(full, peer), run)
            .await
            .unwrap();
        assert_eq!(result.executor.node, full.to_string());
        first.await.unwrap();
        second.abort();
    }
}
