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
use crate::warmup::RecentWorkspaces;
use crate::workspace::WorkspaceUse;
use crate::workspace::usage::in_use_under;
use std::time::SystemTime;

struct Node {
    dir: tempfile::TempDir,
    storage: PathBuf,
    recent: Arc<RecentWorkspaces>,
    client: Framed<tokio::net::TcpStream, ProdCodeCodec>,
}

/// A gateway over a temporary storage root and one open connection to it: no real network node.
async fn serve() -> Node {
    let dir = tempfile::tempdir().unwrap();
    let storage = dir.path().join("storage");
    std::fs::create_dir_all(&storage).unwrap();
    let storage = std::fs::canonicalize(storage).unwrap();
    let state = ServerState::new(storage.clone());
    let recent = Arc::new(RecentWorkspaces::open(&storage));
    state.workspace_manager.record_recent(Arc::clone(&recent));
    let state = Arc::new(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    tokio::spawn(async move {
        let (socket, peer) = listener.accept().await.unwrap();
        crate::session::client_handler::handle_client(socket, peer, state).await
    });
    Node {
        dir,
        storage,
        recent,
        client: Framed::new(client, ProdCodeCodec::new()),
    }
}

/// The bytes of the files `copy_with_target` writes.
const COPY_BYTES: u64 = 1000 + 2000 + 10;

impl Node {
    /// A copy with sources, a `target/` directory, its sync metadata and two recorded engines.
    fn copy_with_target(&self, name: &str) -> PathBuf {
        let copy = self.storage.join(name);
        for (file, size) in [
            ("src/main.rs", 1000),
            ("target/debug/app", 2000),
            ("target/debug/deps/lib.rlib", 10),
        ] {
            let file = copy.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, vec![b'x'; size]).unwrap();
        }
        let meta = self.storage.join(".prod-code-sync-meta").join(name);
        std::fs::create_dir_all(&meta).unwrap();
        std::fs::write(meta.join("tsconfig.prod-code-sync-stamp"), "1\n").unwrap();
        self.recent.touch(&copy, "rust");
        self.recent.touch(&copy, "go");
        copy
    }

    fn recorded(&self) -> usize {
        // Read the file, as a restart would.
        let age = Duration::from_secs(10 * 365 * 24 * 3600);
        let now_ms = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        RecentWorkspaces::open(&self.storage)
            .newest(100, age, now_ms)
            .len()
    }

    async fn drop_key(&mut self, key: &str, wait_secs: u64) -> DropWorkspaceResponse {
        self.client
            .send(WireMessage::DropWorkspaceRequest(DropWorkspaceRequest {
                key: key.into(),
                wait_secs,
            }))
            .await
            .unwrap();
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(30), self.client.next())
                .await
                .expect("an answer")
                .expect("the connection stays open")
                .expect("a frame");
            match frame {
                WireMessage::Pong => continue,
                WireMessage::DropWorkspaceResponse(resp) => return resp,
                other => panic!("unexpected answer {other:?}"),
            }
        }
    }

    /// Every path under the storage root, relative to it.
    fn listing(&self) -> Vec<String> {
        let mut found = Vec::new();
        let mut pending = vec![self.storage.clone()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                found.push(
                    path.strip_prefix(&self.storage)
                        .unwrap()
                        .display()
                        .to_string(),
                );
                if path.is_dir() {
                    pending.push(path);
                }
            }
        }
        found.sort();
        found
    }
}

#[tokio::test]
#[cfg(unix)]
async fn hard_links_do_not_inflate_drop_or_count_surviving_files() {
    let mut node = serve().await;
    let copy = node.copy_with_target("app--0123abcd");
    std::fs::hard_link(copy.join("target/debug/app"), copy.join("alias")).unwrap();
    let outside = node.storage.join("kept");
    std::fs::hard_link(copy.join("src/main.rs"), &outside).unwrap();
    let resp = node.drop_key("app--0123abcd", 0).await;
    assert_eq!(resp.outcome, DropOutcome::Removed);
    assert_eq!(resp.bytes_freed, COPY_BYTES - 1000);
    assert_eq!(std::fs::metadata(outside).unwrap().len(), 1000);
}

#[tokio::test]
async fn a_dropped_copy_goes_with_its_target_metadata_and_recent_entry() {
    let mut node = serve().await;
    let copy = node.copy_with_target("app--0123abcd");
    let meta = node.storage.join(".prod-code-sync-meta/app--0123abcd");
    assert_eq!(node.recorded(), 2);

    let resp = node.drop_key("app--0123abcd", 0).await;

    assert_eq!(resp.outcome, DropOutcome::Removed, "{resp:?}");
    assert_eq!(resp.bytes_freed, COPY_BYTES);
    assert!(!copy.exists(), "the copy is gone");
    assert!(!meta.exists(), "its metadata directory is gone");
    assert_eq!(node.recorded(), 0, "its recent-workspaces entries are gone");
    assert!(
        node.listing().iter().all(|p| !p.contains("pruning")),
        "no half-removed copy is left: {:?}",
        node.listing()
    );
}

#[tokio::test]
async fn a_copy_in_use_is_busy_at_once_and_untouched_until_the_use_ends() {
    let mut node = serve().await;
    let copy = node.copy_with_target("app--0123abcd");
    let held = WorkspaceUse::enter(&copy);

    let started = Instant::now();
    let resp = node.drop_key("app--0123abcd", 0).await;

    assert_eq!(resp.outcome, DropOutcome::Busy, "{resp:?}");
    assert!(started.elapsed() < Duration::from_secs(1), "busy at once");
    assert!(
        copy.join("target/debug/app").is_file(),
        "the copy is untouched"
    );
    assert!(in_use_under(&copy), "the running use is untouched");
    assert_eq!(node.recorded(), 2);

    drop(held);
    let resp = node.drop_key("app--0123abcd", 0).await;
    assert_eq!(resp.outcome, DropOutcome::Removed, "{resp:?}");
    assert!(!copy.exists());
}

/// The pin marker only keeps the automatic cleanup away: an explicit drop removes the copy.
#[tokio::test]
async fn a_copy_carrying_the_pin_marker_is_still_removed_by_an_explicit_drop() {
    let mut node = serve().await;
    let copy = node.copy_with_target("app--0123abcd");
    crate::workspace::record_pin(&copy, true);
    assert!(crate::workspace::is_pinned(&copy));

    let resp = node.drop_key("app--0123abcd", 0).await;

    assert_eq!(resp.outcome, DropOutcome::Removed, "{resp:?}");
    assert!(!copy.exists(), "the pinned copy is gone");
    assert_eq!(node.recorded(), 0);
}

#[tokio::test]
async fn a_wait_ends_when_the_use_does_and_answers_busy_when_the_time_is_up() {
    let mut node = serve().await;
    let copy = node.copy_with_target("app--0123abcd");
    let held = WorkspaceUse::enter(&copy);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        drop(held);
    });
    let started = Instant::now();
    let resp = node.drop_key("app--0123abcd", 10).await;
    assert_eq!(resp.outcome, DropOutcome::Removed, "{resp:?}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "it did not wait the whole time: {:?}",
        started.elapsed()
    );
    assert!(!copy.exists());

    let other = node.copy_with_target("lib--4567ef01");
    let _held = WorkspaceUse::enter(&other);
    let started = Instant::now();
    let resp = node.drop_key("lib--4567ef01", 1).await;
    let waited = started.elapsed();
    assert_eq!(resp.outcome, DropOutcome::Busy, "{resp:?}");
    assert!(
        waited >= Duration::from_millis(900) && waited < Duration::from_secs(4),
        "it waited about wait_secs: {waited:?}"
    );
    assert!(other.join("target/debug/app").is_file());
}

#[tokio::test]
async fn an_unknown_or_unfit_key_creates_nothing() {
    let mut node = serve().await;
    node.copy_with_target("app--0123abcd");
    let worktree = node.copy_with_target("app--wt-9f");
    std::fs::create_dir_all(node.dir.path().join("outside")).unwrap();
    let before = node.listing();

    let resp = node.drop_key("nope--abc123", 0).await;
    assert_eq!(resp.outcome, DropOutcome::NotFound, "{resp:?}");

    for key in [
        "../outside",
        "..",
        "app--0123abcd/../app--0123abcd",
        "sub/app--0123abcd",
        "sub\\app--0123abcd",
        ".prod-code-sync-meta",
        ".hidden--abc",
        "app--wt-9f",
        "",
    ] {
        let resp = node.drop_key(key, 0).await;
        assert_eq!(resp.outcome, DropOutcome::Refused, "{key:?}: {resp:?}");
        assert!(resp.reason.is_some(), "{key:?} says why");
    }

    assert_eq!(node.listing(), before, "the storage directory is unchanged");
    assert!(worktree.join("target/debug/app").is_file());
    assert!(node.dir.path().join("outside").is_dir());
}

#[tokio::test]
async fn an_exact_worktree_drop_preserves_the_parent_and_sibling() {
    let mut node = serve().await;
    let parent = node.copy_with_target("app--0123abcd");
    let sibling = node.copy_with_target("app--wt-9876abcd");
    let selected = node.copy_with_target("app--wt-1234abcd");
    let resp = node.drop_key("app--wt-1234abcd", 0).await;
    assert_eq!(resp.outcome, DropOutcome::Removed, "{resp:?}");
    assert!(!selected.exists());
    assert!(parent.join("target/debug/app").is_file());
    assert!(sibling.join("target/debug/app").is_file());
}

#[tokio::test]
async fn a_worktree_copy_recorded_against_the_base_is_left_alone() {
    let mut node = serve().await;
    node.copy_with_target("app--0123abcd");
    let worktree = node.copy_with_target("app--wt-9f");
    crate::workspace::base_link::record(&worktree, "app--0123abcd");

    let resp = node.drop_key("app--0123abcd", 0).await;

    assert_eq!(resp.outcome, DropOutcome::Removed, "{resp:?}");
    assert!(!node.storage.join("app--0123abcd").exists());
    assert!(worktree.join("target/debug/app").is_file());
    assert_eq!(
        crate::workspace::base_link::recorded(&worktree).as_deref(),
        Some("app--0123abcd"),
        "the worktree copy keeps its record"
    );
    assert!(
        node.recorded() > 0,
        "the worktree copy keeps its recent entries"
    );
}
