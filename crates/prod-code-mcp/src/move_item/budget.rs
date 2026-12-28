/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::check::Finding;
use super::ownership::normalize;
use crate::diagnostics::DocDiagnostic;
use anyhow::{Context, Result};
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::time::Instant;

/// A move has one interactive budget, rather than fresh 180/300-second session/query
/// allowances for every declaration, reference, baseline and proposed diagnostic (#1142).
pub(super) struct MoveBudget {
    planned: Instant,
    checked: Instant,
}

/// What it has for its questions about the code.
const PLANNING: u64 = 60;
/// Those and the check of the result, below the 150 seconds after which a client gives up. The
/// compiler can take 15 of them for a large crate, and what it finds can change the result.
const ALL: u64 = 110;

/// What it waits before it asks for the index again.
const PAUSE: Duration = Duration::from_secs(1);

/// What `future` gives until then.
async fn until<T>(
    (deadline, seconds): (Instant, u64),
    stage: &str,
    future: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::time::timeout_at(deadline, future)
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "move exceeded its budget of {seconds} seconds while {stage}; nothing was \
                 written. Run `prod-code cluster` to inspect analyzer capacity, then retry on a \
                 ready node"
            )
        })?
        .with_context(|| format!("move failed while {stage}; nothing was written"))
}

impl MoveBudget {
    pub(super) fn new() -> Self {
        let now = Instant::now();
        Self {
            planned: now + Duration::from_secs(PLANNING),
            checked: now + Duration::from_secs(ALL),
        }
    }

    pub(super) async fn run<T>(
        &self,
        stage: &str,
        future: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        until((self.planned, PLANNING), stage, future).await
    }

    /// The same for a question that needs the index of the project. A node refuses it while the index is
    /// behind, and that of a large project is so for half a minute after the move before this one.
    pub(super) async fn run_on_index<T, F>(&self, stage: &str, ask: impl Fn() -> F) -> Result<T>
    where
        F: Future<Output = Result<T>>,
    {
        loop {
            let started = Instant::now();
            let answer = self.run(stage, ask()).await;
            let is_behind = |error: &anyhow::Error| {
                let text = format!("{error:#}");
                text.contains("index") && text.contains("ask again")
            };
            // The node has waited too before it said so. The next time can take as long.
            let next = Instant::now() + PAUSE + started.elapsed();
            if !answer.as_ref().is_err_and(is_behind) || next >= self.planned {
                return answer;
            }
            tokio::time::sleep(PAUSE).await;
        }
    }

    pub(super) async fn validate(
        &self,
        remote: SocketAddr,
        root: &Path,
        edits: &[(PathBuf, String)],
        (callers, moved): (&[PathBuf], &[(PathBuf, PathBuf)]),
    ) -> Result<Vec<Finding>> {
        // One that stays and is a part of the move all the same is no file of another place.
        let moved = moved.iter().filter(|(new, old)| new != old);
        let moved: Vec<(PathBuf, PathBuf)> = moved.cloned().collect();
        let reports =
            crate::diagnostics::validate_moved_texts(remote, root, edits, callers, &moved);
        let stage = "validating proposed files";
        let reports = until((self.checked, ALL), stage, reports).await?;
        let found = reports.into_iter().map(|it| {
            let file = normalize(&root.join(&it.file));
            findings(file, it.items)
        });
        Ok(found.flatten().collect())
    }

    /// What the compiler finds in the files as they are. `None` when it does not say so.
    pub(super) async fn known(
        &self,
        remote: SocketAddr,
        root: &Path,
        files: &[PathBuf],
    ) -> Option<Vec<Finding>> {
        let reports = crate::diagnostics::validate_texts(remote, root, &[], files);
        let reports = until((self.checked, ALL), "looking at the old files", reports).await;
        let found = reports.ok()?.into_iter().map(|it| {
            let all = [it.items, it.preexisting].concat();
            findings(normalize(&root.join(&it.file)), all)
        });
        Some(found.flatten().collect())
    }
}

fn findings(file: PathBuf, items: Vec<DocDiagnostic>) -> Vec<Finding> {
    let found = items.into_iter().map(|it| Finding {
        file: file.clone(),
        line: it.line,
        column: it.col,
        code: it.code.unwrap_or_default(),
        is_error: it.severity == "error",
        message: it.message,
    });
    found.collect()
}

pub(crate) async fn document_symbols(
    remote: SocketAddr,
    root: &Path,
    file: &Path,
) -> Result<serde_json::Value> {
    let uri = url::Url::from_file_path(file)
        .map_err(|_| anyhow::anyhow!("invalid path {:?}", file))?
        .to_string();
    crate::tools::execute_lsp_query(
        remote,
        root,
        file,
        "textDocument/documentSymbol",
        serde_json::json!({ "textDocument": { "uri": uri } }),
    )
    .await
}

/// A stalled compiler must not hide an already computed preview. Apply uses
/// the ordinary validation path and propagates failures.
pub(super) async fn preview_validation<T>(
    validation: impl Future<Output = Result<Vec<T>>>,
    limit: Duration,
) -> Result<(Vec<T>, Option<String>)> {
    match tokio::time::timeout(limit, validation).await {
        Ok(Ok(errors)) => Ok((errors, None)),
        Ok(Err(error)) => {
            let why = format!("{error:#}");
            if why.contains("Timeout waiting for response to 'textDocument/diagnostic'")
                || why.contains("move exceeded its budget of")
                || why.contains("waiting for compiler diagnostics")
            {
                Ok((vec![], Some(why)))
            } else {
                Err(error)
            }
        }
        Err(_) => Ok((
            vec![],
            Some(format!(
                "still waiting for compiler diagnostics after {} s",
                limit.as_secs()
            )),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::super::execute::move_within;
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use prod_code_protocol::{ProdCodeCodec, WireMessage};
    use prod_code_testkit::{ScriptedGateway, Workspace, answers};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_util::codec::Framed;

    /// A gateway that answers all but the diagnostics.
    async fn stalled(remote: SocketAddr) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let upstream = TcpStream::connect(remote).await.unwrap();
                    let mut client = Framed::new(socket, ProdCodeCodec::new());
                    let mut server = Framed::new(upstream, ProdCodeCodec::new());
                    loop {
                        tokio::select! {
                            message = client.next() => {
                                let Some(Ok(message)) = message else { break };
                                let is_diagnostic = matches!(&message, WireMessage::LspPayload(it)
                                    if it.contains("textDocument/diagnostic"));
                                if !is_diagnostic && server.send(message).await.is_err() { break; }
                            }
                            message = server.next() => {
                                let Some(Ok(message)) = message else { break };
                                if client.send(message).await.is_err() { break; }
                            }
                        }
                    }
                });
            }
        });
        address
    }

    /// A move whose check never ends says so in time, and leaves the files as they are.
    #[tokio::test]
    async fn a_check_without_an_answer_ends_the_move() {
        let source = "pub fn take() -> u8 {\n    7\n}\n";
        let ws = Workspace::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"shop\"\nedition = \"2024\"\n",
            ),
            ("src/lib.rs", source),
        ]);
        let gateway = ScriptedGateway::start(|method, _| match method {
            "textDocument/documentSymbol" => {
                serde_json::json!([answers::document_symbol("take", 12, 1, 3, 8)])
            }
            _ => serde_json::json!([]),
        });
        let gateway = gateway.await;
        let remote = stalled(gateway.addr()).await;
        let now = Instant::now();
        let budget = MoveBudget {
            planned: now + Duration::from_secs(PLANNING),
            checked: now + Duration::from_secs(2),
        };
        let (root, file, target) = (ws.root(), ws.path("src/lib.rs"), ws.path("src/b.rs"));
        let place = (file.as_path(), 1, 8);
        let moved = move_within(budget, remote, &root, place, &target, (true, false));
        let error = format!("{:#}", moved.await.unwrap_err());
        for part in [
            "move exceeded its budget of 110 seconds while validating proposed files",
            "nothing was written",
            "prod-code cluster",
        ] {
            assert!(error.contains(part), "{error}");
        }
        assert!(!target.exists());
        assert_eq!(ws.read("src/lib.rs"), source);
    }

    #[tokio::test]
    async fn an_index_that_is_behind_is_waited_for() {
        let now = Instant::now();
        let budget = |seconds: u64| MoveBudget {
            planned: now + Duration::from_secs(seconds),
            checked: now + Duration::from_secs(seconds),
        };
        let asked = std::cell::Cell::new(0);
        let ask = || async {
            asked.set(asked.get() + 1);
            anyhow::ensure!(
                asked.get() > 1,
                "the ridx index of a is being rebuilt; ask again"
            );
            Ok(asked.get())
        };
        let found = budget(60).run_on_index("finding references", ask).await;
        assert_eq!(found.unwrap(), 2);
        // Without the time for that it says what the node has said.
        let ask = || async { anyhow::bail!("the ridx index of a is being rebuilt; ask again") };
        let found: Result<()> = budget(1).run_on_index("finding references", ask).await;
        let error = format!("{:#}", found.unwrap_err());
        assert!(error.contains("is being rebuilt"), "{error}");
        let ask = || async {
            asked.set(asked.get() + 1);
            anyhow::bail!("connection rejected")
        };
        let found: Result<()> = budget(60).run_on_index("finding references", ask).await;
        assert!(found.is_err());
        assert_eq!(asked.get(), 3);
    }

    #[tokio::test]
    async fn preview_retains_unknown_validation_separately_from_an_empty_report() {
        let result = preview_validation::<()>(std::future::pending(), Duration::ZERO)
            .await
            .unwrap();
        assert!(result.1.unwrap().contains("compiler diagnostics"));
        let failed = async { anyhow::bail!("connection rejected") };
        assert!(
            preview_validation::<()>(failed, Duration::from_secs(1))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn move_budget_is_shared_by_all_planning_phases() {
        let end = Instant::now() + Duration::from_millis(30);
        let budget = MoveBudget {
            planned: end,
            checked: end,
        };
        budget
            .run("finding references", async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Ok(())
            })
            .await
            .unwrap();
        let started = Instant::now();
        let error = budget
            .run(
                "validating proposed files",
                std::future::pending::<Result<()>>(),
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(started.elapsed() < Duration::from_millis(100));
        assert!(error.contains("validating proposed files"), "{error}");
        assert!(error.contains("nothing was written"), "{error}");
    }
}
