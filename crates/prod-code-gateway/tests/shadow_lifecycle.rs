/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

#![cfg(unix)]
// The overlay lifecycle tests run only on Linux, the one platform with overlay shadows; their
// helpers are idle elsewhere (#1436).
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

#[path = "shadow_lifecycle/gateway.rs"]
mod gateway;
#[path = "shadow_lifecycle/support.rs"]
mod support;

use gateway::{
    Gateway, OwnedProcessGroup, REQUEST_TIMEOUT, Unready, status_query, unused_addr,
    wait_for_failure,
};
use prod_code_gateway::shadow::{HYPOTHESIS_DIR_PREFIX, OWNERSHIP_LOCK_FILE, default_root};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use support::{
    AbortOnDrop, active_hypothesis, assert_shadow_succeeded, before, require_overlay,
    shadow_request, wait_for_path,
};
use tempfile::TempDir;

#[test]
fn sibling_storage_roots_get_distinct_namespaces_and_aliases_do_not() {
    let fixture = TempDir::new().expect("fixture");
    let first = fixture.path().join("storage-a");
    let second = fixture.path().join("storage-b");
    std::fs::create_dir_all(&first).expect("first storage");
    std::fs::create_dir_all(&second).expect("second storage");
    let alias = fixture.path().join("storage-alias");
    std::os::unix::fs::symlink(&first, &alias).expect("storage alias");

    let first_root = default_root(&first);
    let second_root = default_root(&second);
    assert_ne!(first_root, second_root);
    assert_eq!(first_root.parent(), second_root.parent());
    assert_eq!(first_root, default_root(&alias));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gateway_drop_retires_descendants_after_the_leader_exits() {
    let fixture = TempDir::new().expect("fixture");
    let ready = fixture.path().join("held-child.ready");
    let child_pid = fixture.path().join("held-child.pid");
    let mut command = Command::new("sh");
    command
        .args([
            "-c",
            r#"sh -c 'trap "" TERM; printf ready > "$READY"; while :; do sleep 1; done' & echo $! > "$CHILD_PID""#,
        ])
        .env("READY", &ready)
        .env("CHILD_PID", &child_pid)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let child = command.spawn().expect("spawn controlled process group");
    let group = OwnedProcessGroup::for_child(&child);
    let mut gateway = Gateway {
        child,
        group,
        addr: unused_addr(),
        log: fixture.path().join("held-child.log"),
    };
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    wait_for_path(&ready, deadline).await;
    before(
        deadline,
        async {
            loop {
                if gateway
                    .child
                    .try_wait()
                    .expect("inspect exited parent")
                    .is_some()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        },
        "fixture parent exit",
    )
    .await;
    let pid: i32 = std::fs::read_to_string(&child_pid)
        .expect("child pid")
        .trim()
        .parse()
        .expect("numeric child pid");
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "held child must be alive");

    drop(gateway);

    before(
        deadline,
        async {
            loop {
                let exists = unsafe { libc::kill(pid, 0) } == 0
                    || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                if !exists {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        },
        "held child cleanup",
    )
    .await;
}

/// The cause of the flaky "one active hypothesis" counts of 0 and 2. A test reserves a free
/// port by binding and dropping it, so another test can be handed the same port before the
/// first gateway binds it. The gateway that loses the bind exits, but the readiness probe was
/// answered by the winner, so both tests then send their requests to one gateway: its root
/// holds two hypotheses and the other test's root none. Readiness has to mean that the
/// gateway that was spawned is the one answering.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gateway_is_not_ready_while_another_gateway_answers_on_its_address() {
    let fixture = TempDir::new().expect("fixture");
    let storage_a = fixture.path().join("storage-a");
    let storage_b = fixture.path().join("storage-b");
    std::fs::create_dir_all(storage_a.join("workspace")).expect("workspace a");
    std::fs::create_dir_all(storage_b.join("workspace")).expect("workspace b");

    let mut owner = Gateway::start(&storage_a, None, fixture.path(), "owner").await;
    let mut rival = Gateway::spawn_at(owner.addr, &storage_b, None, fixture.path(), "rival");
    let outcome = rival.wait_ready(Instant::now() + REQUEST_TIMEOUT).await;
    match outcome {
        Err(Unready::AddressTaken { answered_by }) => {
            assert_eq!(answered_by, owner.child.id(), "the owner answers");
        }
        other => panic!("a gateway whose address another gateway holds was ready: {other:?}"),
    }
    drop(rival);
    owner.stop().await;
}

/// Starting a gateway on an address that is already served must end on another address, with
/// the started gateway answering there.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn start_moves_to_another_address_when_the_first_is_served_by_another_gateway() {
    let fixture = TempDir::new().expect("fixture");
    let storage_a = fixture.path().join("storage-a");
    let storage_b = fixture.path().join("storage-b");
    std::fs::create_dir_all(storage_a.join("workspace")).expect("workspace a");
    std::fs::create_dir_all(storage_b.join("workspace")).expect("workspace b");

    let mut owner = Gateway::start(&storage_a, None, fixture.path(), "owner").await;
    let taken = owner.addr;
    let mut offered = vec![taken].into_iter();
    let mut second = Gateway::start_on(
        || offered.next().unwrap_or_else(unused_addr),
        &storage_b,
        None,
        fixture.path(),
        "second",
    )
    .await;

    assert_ne!(second.addr, taken, "the taken address was kept");
    let answered = status_query(second.addr, Instant::now() + REQUEST_TIMEOUT)
        .await
        .expect("second gateway answers");
    assert_eq!(answered.server_pid, second.child.id());
    second.stop().await;
    owner.stop().await;
}

/// The ordering the process-id check alone misses: the winner of a reserved port has bound it
/// but does not answer status yet, so the gateway that lost the bind exits with address-in-use
/// before any probe can name an answering process. That exit is a lost address, not a failure.
/// The holder here binds and never answers, which fixes that ordering.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_bind_before_the_holder_answers_moves_start_to_another_address() {
    let fixture = TempDir::new().expect("fixture");
    let storage = fixture.path().join("storage");
    std::fs::create_dir_all(storage.join("workspace")).expect("workspace");
    let holder = std::net::TcpListener::bind("127.0.0.1:0").expect("silent holder");
    let held = holder.local_addr().expect("held address");

    let mut lost = Gateway::spawn_at(held, &storage, None, fixture.path(), "lost");
    let outcome = lost.wait_ready(Instant::now() + REQUEST_TIMEOUT).await;
    assert!(matches!(outcome, Err(Unready::AddressInUse)), "{outcome:?}");
    drop(lost);

    let mut offered = vec![held].into_iter();
    let mut started = Gateway::start_on(
        || offered.next().unwrap_or_else(unused_addr),
        &storage,
        None,
        fixture.path(),
        "moved",
    )
    .await;
    assert_ne!(started.addr, held, "the held address was kept");
    let answered = status_query(started.addr, Instant::now() + REQUEST_TIMEOUT)
        .await
        .expect("started gateway answers");
    assert_eq!(answered.server_pid, started.child.id());
    started.stop().await;
    drop(holder);
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_a_shadow_request_cleans_its_active_hypothesis() {
    require_overlay();
    let fixture = TempDir::new().expect("fixture");
    let storage = fixture.path().join("storage");
    let workspace = storage.join("workspace");
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::write(workspace.join("value.txt"), "original\n").expect("original");

    let mut gateway = Gateway::start(&storage, None, fixture.path(), "cancel").await;
    let ready = fixture.path().join("cancel.ready");
    let release = fixture.path().join("cancel.release");
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let request = AbortOnDrop::new(tokio::spawn(shadow_request(
        gateway.addr,
        ready.clone(),
        release,
        deadline,
    )));
    wait_for_path(&ready, deadline).await;
    let active = active_hypothesis(&default_root(&storage));

    drop(request);

    before(
        deadline,
        async {
            while active.exists() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        },
        "cancelled shadow cleanup",
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(workspace.join("value.txt")).expect("original value"),
        "original\n"
    );
    gateway.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sibling_default_gateways_cannot_sweep_each_others_active_hypotheses() {
    require_overlay();
    let fixture = TempDir::new().expect("fixture");
    let storage_a = fixture.path().join("storage-a");
    let storage_b = fixture.path().join("storage-b");
    let workspace_a = storage_a.join("workspace");
    let workspace_b = storage_b.join("workspace");
    std::fs::create_dir_all(&workspace_a).expect("workspace a");
    std::fs::create_dir_all(&workspace_b).expect("workspace b");
    std::fs::write(workspace_a.join("value.txt"), "original\n").expect("original a");
    std::fs::write(workspace_b.join("value.txt"), "other\n").expect("original b");

    let mut first = Gateway::start(&storage_a, None, fixture.path(), "default-first").await;
    let ready = fixture.path().join("default.ready");
    let release = fixture.path().join("default.release");
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut request = AbortOnDrop::new(tokio::spawn(shadow_request(
        first.addr,
        ready.clone(),
        release.clone(),
        deadline,
    )));
    wait_for_path(&ready, deadline).await;
    let active = active_hypothesis(&default_root(&storage_a));
    assert_eq!(
        std::fs::read_to_string(active.join("upper/value.txt")).expect("staged value"),
        "staged\n"
    );

    let mut second = Gateway::start(&storage_b, None, fixture.path(), "default-second").await;
    status_query(first.addr, Instant::now() + REQUEST_TIMEOUT)
        .await
        .expect("first gateway still answers while its hypothesis is active");
    std::fs::write(&release, "go\n").expect("release shadow");
    let response = request.complete(deadline).await;
    assert_shadow_succeeded(&response);
    assert_eq!(
        std::fs::read_to_string(workspace_a.join("value.txt")).expect("original value"),
        "original\n"
    );

    second.stop().await;
    first.stop().await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_root_owner_refuses_alias_then_releases_for_stale_cleanup() {
    require_overlay();
    let fixture = TempDir::new().expect("fixture");
    let storage_a = fixture.path().join("storage-a");
    let storage_b = fixture.path().join("storage-b");
    let workspace = storage_a.join("workspace");
    std::fs::create_dir_all(&workspace).expect("workspace");
    std::fs::create_dir_all(&storage_b).expect("second storage");
    std::fs::write(workspace.join("value.txt"), "original\n").expect("original");
    let shared = fixture.path().join("explicit-shadow");

    let mut first =
        Gateway::start(&storage_a, Some(&shared), fixture.path(), "explicit-first").await;
    let lock = shared.join(OWNERSHIP_LOCK_FILE);
    let lock_inode = std::fs::metadata(&lock).expect("ownership lock").ino();
    let ready = fixture.path().join("explicit.ready");
    let release = fixture.path().join("explicit.release");
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut request = AbortOnDrop::new(tokio::spawn(shadow_request(
        first.addr,
        ready.clone(),
        release.clone(),
        deadline,
    )));
    wait_for_path(&ready, deadline).await;
    let active = active_hypothesis(&shared);
    assert_eq!(
        std::fs::read_to_string(active.join("upper/value.txt")).expect("staged value"),
        "staged\n"
    );

    let alias = fixture.path().join("explicit-shadow-alias");
    std::os::unix::fs::symlink(&shared, &alias).expect("shadow-root alias");
    let refused = Gateway::spawn(&storage_b, Some(&alias), fixture.path(), "explicit-refused");
    let error = wait_for_failure(refused).await;
    assert!(
        error.contains("already owned by another gateway"),
        "{error}"
    );
    assert!(error.contains("--shadow-dir"), "{error}");
    assert_eq!(
        std::fs::read_to_string(active.join("upper/value.txt")).expect("undamaged staged value"),
        "staged\n"
    );
    status_query(first.addr, Instant::now() + REQUEST_TIMEOUT)
        .await
        .expect("first gateway still answers after refusal");

    std::fs::write(&release, "go\n").expect("release shadow");
    let response = request.complete(deadline).await;
    assert_shadow_succeeded(&response);
    assert_eq!(
        std::fs::read_to_string(workspace.join("value.txt")).expect("original value"),
        "original\n"
    );
    first.stop().await;

    let stale = shared.join(format!("{HYPOTHESIS_DIR_PREFIX}abandoned"));
    std::fs::create_dir_all(stale.join("upper")).expect("stale hypothesis");
    std::fs::write(stale.join("upper/output"), "stale\n").expect("stale output");
    let unrelated = shared.join("unrelated");
    std::fs::create_dir_all(&unrelated).expect("unrelated entry");
    let mut later =
        Gateway::start(&storage_b, Some(&shared), fixture.path(), "explicit-later").await;
    assert!(!stale.exists(), "abandoned hypothesis was swept");
    assert!(unrelated.exists(), "unrelated root entry is preserved");
    assert_eq!(
        std::fs::metadata(&lock)
            .expect("stable ownership lock")
            .ino(),
        lock_inode,
        "startup must keep the same lock inode"
    );
    later.stop().await;
}
