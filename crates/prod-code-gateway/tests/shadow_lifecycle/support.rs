/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Request, wait and assertion helpers shared by the shadow lifecycle tests.

use futures_util::{SinkExt, StreamExt};
use prod_code_gateway::shadow::{HYPOTHESIS_DIR_PREFIX, overlay_unavailable};
use prod_code_protocol::{
    FileDelta, ProdCodeCodec, ShadowHypothesis, ShadowRunRequest, ShadowRunResponse, WireMessage,
};
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::task::JoinHandle;
use tokio_util::codec::Framed;

pub(crate) struct AbortOnDrop<T> {
    task: Option<JoinHandle<T>>,
}

impl<T> AbortOnDrop<T> {
    pub(crate) fn new(task: JoinHandle<T>) -> Self {
        Self { task: Some(task) }
    }

    pub(crate) async fn complete(&mut self, deadline: Instant) -> T {
        let joined = before(
            deadline,
            self.task.as_mut().expect("request task"),
            "join request",
        )
        .await
        .expect("request task panicked");
        self.task.take();
        joined
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

pub(crate) async fn before<T>(
    deadline: Instant,
    future: impl Future<Output = T>,
    operation: &str,
) -> T {
    tokio::time::timeout_at(deadline.into(), future)
        .await
        .unwrap_or_else(|_| panic!("{operation} timed out"))
}

pub(crate) async fn wait_for_path(path: &Path, deadline: Instant) {
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

pub(crate) async fn shadow_request(
    addr: SocketAddr,
    ready: PathBuf,
    release: PathBuf,
    deadline: Instant,
) -> ShadowRunResponse {
    before(
        deadline,
        async {
            let stream = TcpStream::connect(addr)
                .await
                .expect("connect for shadow run");
            let mut framed = Framed::new(stream, ProdCodeCodec::new());
            framed
                .send(WireMessage::ShadowRunRequest(ShadowRunRequest {
                    client_workspace_root: "/fixture/client/workspace".to_string(),
                    base_workspace_name: Some("workspace".to_string()),
                    hypotheses: vec![ShadowHypothesis {
                        name: "waiting".to_string(),
                        files: vec![FileDelta {
                            relative_path: "value.txt".to_string(),
                            content: Some(b"staged\n".to_vec()),
                            is_executable: false,
                        }],
                    }],
                    command: vec![
                        "sh".to_string(),
                        "-c".to_string(),
                        "printf ready > \"$READY\"; while [ ! -f \"$RELEASE\" ]; do sleep 0.05; done; test \"$(cat value.txt)\" = staged; cat value.txt".to_string(),
                    ],
                    env: vec![
                        ("READY".to_string(), ready.to_string_lossy().into_owned()),
                        ("RELEASE".to_string(), release.to_string_lossy().into_owned()),
                    ],
                    timeout_secs: 20,
                    subdir: None,
                    parallel: 1,
                    tail_bytes: 4096,
                    in_memory: false,
                    client_agent: Some("issue591-test".to_string()),
                    client_host: Some("private-fixture".to_string()),
                }))
                .await
                .expect("send shadow request");
            let message = framed
                .next()
                .await
                .expect("gateway closed before shadow response")
                .expect("decode shadow response");
            match message {
                WireMessage::ShadowRunResponse(response) => response,
                other => panic!("unexpected shadow response: {other:?}"),
            }
        },
        "shadow request flow",
    )
    .await
}

pub(crate) fn assert_shadow_succeeded(response: &ShadowRunResponse) {
    assert_eq!(response.mode, "overlay", "overlay coverage is required");
    assert_eq!(response.error, None);
    assert_eq!(response.results.len(), 1);
    let result = &response.results[0];
    assert_eq!(result.exit_code, Some(0), "{result:?}");
    assert_eq!(result.error, None, "{result:?}");
    assert!(
        String::from_utf8_lossy(result.output_tail.as_deref().unwrap_or_default())
            .contains("staged")
    );
}

pub(crate) fn active_hypothesis(root: &Path) -> PathBuf {
    let entries: Vec<_> = std::fs::read_dir(root)
        .expect("read shadow root")
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(HYPOTHESIS_DIR_PREFIX)
        })
        .map(|entry| entry.path())
        .collect();
    assert_eq!(entries.len(), 1, "one active hypothesis in {root:?}");
    entries[0].clone()
}

pub(crate) fn require_overlay() {
    if let Some(reason) = overlay_unavailable() {
        panic!("required overlay lifecycle coverage is unavailable: {reason}");
    }
}
