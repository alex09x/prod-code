/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a command changes in the user's directory: the node its project is remembered on, and
//! what is kept of checkouts that are gone.

use futures_util::{SinkExt, StreamExt};
use prod_code_mcp::cluster::PlacementStore;
use prod_code_protocol::{
    ExecExit, NodePinResponse, ProdCodeCodec, StatusResponse, SyncProbeResponse, SyncResponse,
    WireMessage,
};
use prod_code_testkit::Workspace;
use std::net::SocketAddr;
use std::path::Path;
use tokio::net::{TcpListener, TcpStream};
use tokio_util::codec::Framed;

/// A node that runs every command, or refuses each because its disk is full.
async fn node(full: bool) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(serve(socket, full));
        }
    });
    addr
}

async fn serve(socket: TcpStream, full: bool) {
    let mut framed = Framed::new(socket, ProdCodeCodec::new());
    while let Some(Ok(message)) = framed.next().await {
        let answer = match message {
            WireMessage::StatusRequest => WireMessage::StatusResponse(StatusResponse {
                detected_engines: vec!["rust".into(), "python".into()],
                platform: Some("linux x86_64".into()),
                ..Default::default()
            }),
            WireMessage::NodePinRequest(request) => WireMessage::NodePinResponse(NodePinResponse {
                accepted: true,
                node: request.connected_to,
                reason: None,
            }),
            WireMessage::SyncProbeRequest(request) => {
                WireMessage::SyncProbeResponse(SyncProbeResponse {
                    server_workspace_root: request.client_workspace_root,
                    seeded: false,
                    files_deleted: 0,
                    missing: vec![],
                })
            }
            WireMessage::SyncRequest(request) => WireMessage::SyncResponse(SyncResponse {
                server_workspace_root: request.client_workspace_root,
                files_updated: 0,
                files_deleted: 0,
                bytes_transferred: 0,
                duration_ms: 0,
                workspace_was_fresh: false,
                stale_paths: vec![],
            }),
            WireMessage::ExecRequest(request) => WireMessage::ExecExit(ExecExit {
                exit_code: (!full).then_some(0),
                duration_ms: u64::from(!full),
                server_workspace_root: request.client_workspace_root,
                timed_out: false,
                error: full.then(|| "refused: node full-1 has only 4% free on /srv/ws".into()),
                usage: None,
                platform: None,
            }),
            _ => return,
        };
        if framed.send(answer).await.is_err() {
            return;
        }
    }
}

/// A Rust project with a Python project in `py`, and the user's directory beside it.
struct Checkout {
    files: Workspace,
    home: tempfile::TempDir,
}

impl Checkout {
    fn new() -> Self {
        let files = Workspace::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            ("src/lib.rs", "pub fn price() {}\n"),
            (
                "py/pyproject.toml",
                "[project]\nname = \"shop\"\nversion = \"0.1\"\n",
            ),
            ("py/shop.py", "PRICE = 1\n"),
        ]);
        Self {
            files,
            home: tempfile::tempdir().unwrap(),
        }
    }

    fn places(&self) -> PlacementStore {
        PlacementStore::at(self.state().join("placement.json"))
    }

    fn state(&self) -> std::path::PathBuf {
        self.home.path().join(".local/share/prod_code")
    }

    /// The name under which the node of the whole checkout is remembered.
    fn name(&self) -> String {
        prod_code_mcp::sync::workspace_identity(&self.files.root()).name
    }

    /// Runs a command in `folder`, with `options` before it.
    async fn run(&self, folder: &Path, options: &[&str], nodes: Option<&str>) {
        let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_prod-code"));
        command
            .args(options)
            .args(["exec", "--", "build"])
            .env("HOME", self.home.path())
            .env_remove("PROD_CODE_REMOTE")
            .env_remove("PROD_CODE_PIN_NODE")
            .env_remove("PROD_CODE_NODE")
            .current_dir(folder);
        if let Some(nodes) = nodes {
            command.env("PROD_CODE_REMOTE", nodes);
        }
        let output = command.output().await.unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{}: {said}", folder.display());
    }

    /// The folder and the name of the whole checkout, and of the project in it.
    fn projects(&self) -> [(std::path::PathBuf, String); 2] {
        let name = self.name();
        let python = format!("{name}#python");
        [(self.files.root(), name), (self.files.path("py"), python)]
    }
}

/// Any command looks for checkouts that are gone. One may end before the look does, so the next
/// ones go on with it.
#[tokio::test]
async fn commands_remove_what_is_kept_of_deleted_checkouts() {
    let checkout = Checkout::new();
    let records = checkout.state().join("sync");
    std::fs::create_dir_all(&records).unwrap();
    let old = records.join("0123456789abcdef-0123456789abcdef.json");
    let file = std::fs::File::create(&old).unwrap();
    let month = std::time::Duration::from_secs(31 * 24 * 60 * 60);
    file.set_modified(std::time::SystemTime::now() - month)
        .unwrap();
    let node = node(false).await.to_string();
    let mut commands = 0;
    while old.exists() {
        commands += 1;
        assert!(commands < 50, "still there after {commands} commands");
        let root = checkout.files.root();
        checkout.run(&root, &["--remote", &node], None).await;
    }
    let left = std::fs::read_dir(&records).unwrap().count();
    assert_eq!(left, 2, "the record and the receipt of the checkout itself");
}

fn elsewhere() -> SocketAddr {
    "127.0.0.1:1".parse().unwrap()
}

/// A command on a node that was named for it took the checkout along, and the next question went
/// to a cold copy there. A project without a node still gets one.
#[tokio::test]
async fn a_command_on_a_named_node_leaves_the_project_on_its_own() {
    let checkout = Checkout::new();
    let places = checkout.places();
    let named = node(false).await;
    for (folder, key) in checkout.projects() {
        for before in [None, Some(elsewhere())] {
            if let Some(node) = before {
                places.remember(&key, node);
            }
            let node = named.to_string();
            checkout.run(&folder, &["--remote", &node], None).await;
            let after = places.remembered(&key);
            assert_eq!(after, Some(before.unwrap_or(named)), "{key}");
        }
    }
}

/// The lookups of a project go to the node of its last command, which has what the command
/// installed there. A project inside the checkout does not take the whole checkout along.
#[tokio::test]
async fn a_project_goes_to_the_node_of_its_last_command() {
    let checkout = Checkout::new();
    let places = checkout.places();
    let (full, free) = (node(true).await, node(false).await);
    let both = format!("{full},{free}");
    for (folder, key) in checkout.projects() {
        for (options, nodes, before) in [
            // The only node there is.
            (vec![], Some(free.to_string()), elsewhere()),
            // The node of the project refuses the command, and another one takes it.
            (vec!["--remote", &both], None, full),
        ] {
            places.remember(&checkout.name(), elsewhere());
            places.remember(&key, before);
            checkout.run(&folder, &options, nodes.as_deref()).await;
            assert_eq!(places.remembered(&key), Some(free), "{key} {options:?}");
            if key != checkout.name() {
                let whole = places.remembered(&checkout.name());
                assert_eq!(whole, Some(elsewhere()), "{options:?}");
            }
        }
    }
}

/// Registered workers are chosen by the coordinator. It had the node of a command remembered
/// before the command ran, also when the command named that node.
#[cfg(unix)]
#[tokio::test]
async fn a_command_on_a_named_worker_leaves_the_project_on_its_own() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::UnixListener;
    let checkout = Checkout::new();
    let places = checkout.places();
    let workers = checkout.home.path().join(".prod-code/nodes");
    std::fs::create_dir_all(&workers).unwrap();
    let list = [(20001, "home"), (20002, "other")].map(
        |(id, name)| serde_json::json!({"id":id,"name":name,"ssh":name,"port":9400,"engines":[]}),
    );
    std::fs::write(
        workers.join("workers.json"),
        serde_json::to_vec(&list).unwrap(),
    )
    .unwrap();
    for id in [20001, 20002] {
        let backend = node(false).await;
        let worker = UnixListener::bind(workers.join(format!("{id}.sock"))).unwrap();
        tokio::spawn(async move {
            while let Ok((mut client, _)) = worker.accept().await {
                tokio::spawn(async move {
                    let mut node = TcpStream::connect(backend).await.unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut node).await;
                });
            }
        });
    }
    // The coordinator takes the last worker that it may choose.
    let coordinator = UnixListener::bind(workers.join("control.sock")).unwrap();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = coordinator.accept().await {
            let mut head = [0; 8];
            client.read_exact(&mut head).await.unwrap();
            let length = u32::from_be_bytes(head[4..].try_into().unwrap());
            let mut asked = vec![0; length as usize];
            client.read_exact(&mut asked).await.unwrap();
            let asked: serde_json::Value = serde_json::from_slice(&asked).unwrap();
            let last = asked["nodes"].as_array().unwrap().last().unwrap();
            client.write_all(last.to_string().as_bytes()).await.unwrap();
        }
    });
    let [home, other] = [20001, 20002].map(|port| SocketAddr::from(([127, 0, 0, 1], port)));
    for (folder, key) in checkout.projects() {
        for (options, after) in [
            (&["--remote", "other"][..], home),
            (&["--pin-node", "other"], home),
            (&[], other),
        ] {
            places.remember(&key, home);
            checkout.run(&folder, options, None).await;
            assert_eq!(places.remembered(&key), Some(after), "{key} {options:?}");
        }
    }
}
