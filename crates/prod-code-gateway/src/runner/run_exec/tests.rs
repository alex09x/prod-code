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
use prod_code_protocol::ExecChanges;

struct Run {
    storage: tempfile::TempDir,
    messages: Vec<WireMessage>,
}

impl Run {
    fn workspace(&self) -> PathBuf {
        self.storage.path().join("ws")
    }

    fn exit(&self) -> &ExecExit {
        match self.messages.last() {
            Some(WireMessage::ExecExit(e)) => e,
            other => panic!("no exit at the end: {other:?}"),
        }
    }

    fn idle(&self) -> Option<prod_code_protocol::ExecIdle> {
        self.messages.iter().find_map(|m| match m {
            WireMessage::ExecIdle(idle) => Some(*idle),
            _ => None,
        })
    }

    /// What the command itself wrote. The gateway's own notes, such as the low-disk warning on
    /// a nearly full runner, are not the command's output (#1928).
    fn output(&self, stderr: bool) -> String {
        let bytes: Vec<u8> = self
            .messages
            .iter()
            .filter(|m| !is_gateway_note(m))
            .filter_map(|m| match m {
                WireMessage::ExecChunk(c) if c.stderr == stderr => c.data.clone(),
                _ => None,
            })
            .flatten()
            .collect();
        String::from_utf8(bytes).unwrap()
    }

    /// The frames the request produced besides the gateway's notes.
    fn frames(&self) -> usize {
        self.messages.iter().filter(|m| !is_gateway_note(m)).count()
    }
}

/// The low-disk warning the gateway adds before the command's output
/// (`[prod-code exec] WARNING: …`). Its other `[prod-code exec]` lines, such as the Git
/// guidance, are part of what the request answers.
fn is_gateway_note(message: &WireMessage) -> bool {
    matches!(
        message,
        WireMessage::ExecChunk(c)
            if c.stderr
                && c.data.as_deref().is_some_and(|d| d.starts_with(b"[prod-code exec] WARNING"))
    )
}

fn request(command: &[&str]) -> ExecRequest {
    ExecRequest {
        client_workspace_root: "/client/ws".to_string(),
        base_workspace_name: Some("ws".to_string()),
        command: command.iter().map(ToString::to_string).collect(),
        env: Vec::new(),
        timeout_secs: 20,
        idle_timeout_secs: 0,
        pull_changes: false,
        subdir: None,
        client_agent: None,
        client_host: Some("unit-host".to_string()),
    }
}

fn sh(script: &str) -> ExecRequest {
    request(&["sh", "-c", script])
}

#[tokio::test]
async fn issue_1799_git_metadata_failure_explains_local_validation() {
    let result = run(request(&["git", "shortlog", "-sne", "HEAD"]), &[], true).await;
    assert_eq!(result.exit().exit_code, Some(129));
    let stderr = result.output(true);
    assert!(
        stderr.contains("arguments given outside repository"),
        "{stderr}"
    );
    assert!(stderr.contains("mirror without Git metadata"), "{stderr}");
    assert!(
        stderr.contains("read-only Git validation locally"),
        "{stderr}"
    );
    assert!(!result.workspace().join(".git").exists());
}

#[tokio::test]
async fn issue_1799_git_version_needs_no_repository_guidance() {
    let result = run(request(&["git", "--version"]), &[], true).await;
    assert_eq!(result.exit().exit_code, Some(0));
    assert!(result.output(false).starts_with("git version"));
    assert!(!result.output(true).contains("mirror without Git metadata"));
}

async fn run(req: ExecRequest, files: &[(&str, &str)], make_workspace: bool) -> Run {
    let storage = tempfile::tempdir().unwrap();
    if make_workspace {
        std::fs::create_dir_all(storage.path().join("ws")).unwrap();
        for (rel, body) in files {
            let path = storage.path().join("ws").join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let (server, _) = listener.accept().await.unwrap();
    let root = storage.path().to_path_buf();
    let metrics_dir = tempfile::tempdir().unwrap();
    let gateway = tokio::spawn(async move {
        let metrics = metrics::Metrics::new(metrics_dir.path().to_path_buf());
        let manager = WorkspaceManager::new();
        let mut framed = Framed::new(AnyStream::from(server), ProdCodeCodec::new());
        run_exec(&root, &metrics, &manager, &mut framed, req).await
    });
    let mut client = Framed::new(client, ProdCodeCodec::new());
    let mut messages = Vec::new();
    while let Some(Ok(msg)) = client.next().await {
        let done = matches!(msg, WireMessage::ExecExit(_));
        messages.push(msg);
        if done {
            break;
        }
    }
    gateway.await.unwrap().unwrap();
    Run { storage, messages }
}

#[tokio::test]
async fn a_request_that_cannot_run_is_refused_with_its_exact_reason() {
    let missing_dir = |sub: &str| {
        let mut req = sh("true");
        req.subdir = Some(sub.to_string());
        req
    };
    let mut huge = sh("true");
    huge.timeout_secs = MAX_REMOTE_EXEC_TIMEOUT_SECS + 1;
    for (name, req, make_workspace, expected) in [
        (
            "no copy",
            sh("true"),
            false,
            "is not synced to this gateway",
        ),
        ("empty", request(&[]), true, "empty command"),
        (
            "timeout",
            huge,
            true,
            "timeout_secs (604801) exceeds maximum allowed (604800)",
        ),
        (
            "parent",
            missing_dir("../outside"),
            true,
            "invalid working directory '../outside'",
        ),
        (
            "absolute",
            missing_dir("/etc"),
            true,
            "invalid working directory '/etc'",
        ),
        (
            "missing",
            missing_dir("nope/deeper"),
            true,
            "working directory 'nope/deeper' does not exist in workspace ",
        ),
        (
            "spawn",
            request(&["no-such-program-for-unit-tests"]),
            true,
            "failed to start no-such-program-for-unit-tests: ",
        ),
    ] {
        let run = run(req, &[], make_workspace).await;
        let exit = run.exit();
        let error = exit.error.as_deref().unwrap_or_default();
        assert!(error.contains(expected), "{name}: {error}");
        assert_eq!(exit.exit_code, None, "{name}");
        assert_eq!(exit.duration_ms, 0, "{name}");
        assert_eq!(run.frames(), 1, "{name}: nothing else is sent");
    }
}

#[tokio::test]
async fn a_command_runs_in_its_subdir_with_its_env_and_exit_status() {
    let mut req = sh("pwd; echo \"$UNIT_VAR\"; echo oops >&2; exit 3");
    req.subdir = Some("pkg".to_string());
    req.env = vec![("UNIT_VAR".to_string(), "value".to_string())];
    let run = run(req, &[("pkg/a.txt", "a")], true).await;
    let exit = run.exit();
    assert_eq!(exit.exit_code, Some(3));
    assert_eq!(exit.error, None);
    assert!(!exit.timed_out);
    assert!(exit.usage.is_some());
    assert_eq!(
        exit.server_workspace_root,
        run.workspace().to_string_lossy()
    );
    let out = run.output(false);
    let (dir, var) = out.trim_end().split_once('\n').unwrap();
    assert!(dir.ends_with("/ws/pkg"), "{dir}");
    assert_eq!(var, "value");
    assert_eq!(run.output(true), "oops\n");
}

#[tokio::test]
async fn transport_security_production_wiring_scrubs_exec_children() {
    crate::test_cache_support::isolated!();
    let inherited_canaries = [
        ("PROD_CODE_AUTH_TOKEN", "CANARY_INHERITED_AUTH_EXEC"),
        (
            "PROD_CODE_AUTH_TOKEN_FILE",
            "CANARY_INHERITED_AUTH_FILE_EXEC",
        ),
        ("PROD_CODE_TLS_MODE", "CANARY_INHERITED_TLS_MODE_EXEC"),
        ("PROD_CODE_TLS_CERT", "CANARY_INHERITED_TLS_CERT_EXEC"),
        ("PROD_CODE_TLS_KEY", "CANARY_INHERITED_TLS_KEY_EXEC"),
        ("PROD_CODE_TLS_CA", "CANARY_INHERITED_TLS_CA_EXEC"),
        ("PROD_CODE_TLS_PIN", "CANARY_INHERITED_TLS_PIN_EXEC"),
        (
            "PROD_CODE_TLS_SERVER_NAME",
            "CANARY_INHERITED_TLS_NAME_EXEC",
        ),
    ];
    let request_canaries = [
        ("PROD_CODE_AUTH_TOKEN", "CANARY_REQUEST_AUTH_EXEC"),
        ("PROD_CODE_TLS_KEY", "CANARY_REQUEST_TLS_KEY_EXEC"),
    ];
    unsafe {
        for (name, value) in inherited_canaries {
            std::env::set_var(name, value);
        }
    }
    for canaries in [&inherited_canaries[..], &request_canaries[..]] {
        let control = std::process::Command::new("env")
            .env_clear()
            .envs(canaries.iter().copied())
            .output()
            .unwrap();
        let control_stdout = String::from_utf8_lossy(&control.stdout);
        assert!(
            canaries
                .iter()
                .all(|(_, value)| control_stdout.contains(value))
        );
    }

    let mut req = sh("env");
    req.env = request_canaries
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    let run = run(req, &[], true).await;
    assert_eq!(run.exit().exit_code, Some(0));
    let stdout = run.output(false);
    for (name, value) in inherited_canaries.iter().chain(request_canaries.iter()) {
        assert!(!stdout.contains(&format!("{name}=")), "leaked {name}");
        assert!(!stdout.contains(value), "leaked canary for {name}");
    }
    unsafe {
        for (name, _) in inherited_canaries {
            std::env::remove_var(name);
        }
    }
}

/// #2042: the gateway's `RUSTUP_TOOLCHAIN` reaches the command only where the project names no
/// toolchain of its own, and a value the request sets is the one the command gets.
#[tokio::test]
async fn the_gateways_toolchain_yields_to_the_projects_in_the_child() {
    crate::test_cache_support::isolated!();
    unsafe { std::env::set_var("RUSTUP_TOOLCHAIN", "CANARY_GATEWAY_TOOLCHAIN") };
    let probe = || sh("printf '%s' \"${RUSTUP_TOOLCHAIN-unset}\"");
    let toolchain = [(
        "rust-toolchain.toml",
        "[toolchain]\nchannel = \"1.100.0\"\n",
    )];

    let named = run(probe(), &toolchain, true).await;
    assert_eq!(named.output(false), "unset");
    let mut nested = probe();
    nested.subdir = Some("crates/app".to_string());
    let nested = run(nested, &[toolchain[0], ("crates/app/x", "")], true).await;
    assert_eq!(nested.output(false), "unset");

    let bare = run(probe(), &[], true).await;
    assert_eq!(bare.output(false), "CANARY_GATEWAY_TOOLCHAIN");
    let mut asked = probe();
    asked.env = vec![("RUSTUP_TOOLCHAIN".to_string(), "nightly".to_string())];
    assert_eq!(run(asked, &toolchain, true).await.output(false), "nightly");
    unsafe { std::env::remove_var("RUSTUP_TOOLCHAIN") };
}

#[tokio::test]
async fn files_a_command_changed_are_sent_back_before_the_exit() {
    let mut req = sh("printf new > made.txt; printf changed > old.txt; rm gone.txt");
    req.pull_changes = true;
    let run = run(
        req,
        &[("old.txt", "old"), ("gone.txt", "g"), ("same.txt", "s")],
        true,
    )
    .await;
    assert_eq!(run.exit().exit_code, Some(0));
    let changes: Vec<&ExecChanges> = run
        .messages
        .iter()
        .filter_map(|m| match m {
            WireMessage::ExecChanges(c) => Some(c),
            _ => None,
        })
        .collect();
    assert_eq!(changes.len(), 1);
    let summary: Vec<(&str, Option<&[u8]>)> = changes[0]
        .files
        .iter()
        .map(|f| (f.relative_path.as_str(), f.content.as_deref()))
        .collect();
    assert_eq!(
        summary,
        [
            ("gone.txt", None),
            ("made.txt", Some(&b"new"[..])),
            ("old.txt", Some(&b"changed"[..])),
        ]
    );
    assert!(matches!(
        run.messages[run.messages.len() - 2],
        WireMessage::ExecChanges(_)
    ));
}

#[tokio::test]
async fn a_command_past_its_deadline_is_killed_and_flagged() {
    let mut req = request(&["sleep", "30"]);
    req.timeout_secs = 1;
    let started = std::time::Instant::now();
    let run = run(req, &[], true).await;
    assert!(started.elapsed() < Duration::from_secs(15));
    let exit = run.exit();
    assert!(exit.timed_out);
    assert_eq!(exit.exit_code, None);
    assert_eq!(exit.error, None);
    assert_eq!(run.idle(), None, "no idle limit was asked for");
}

#[tokio::test]
async fn a_command_without_progress_is_stopped_long_before_its_deadline() {
    let waits = "echo started; until test -e never; do sleep 0.5; done";
    for script in ["echo started; sleep 60", waits] {
        let mut req = sh(script);
        req.timeout_secs = 50;
        req.idle_timeout_secs = 1;
        let started = std::time::Instant::now();
        let run = run(req, &[], true).await;
        assert!(started.elapsed() < Duration::from_secs(25), "{script}");
        let stopped = prod_code_protocol::ExecIdle {
            limit_secs: 1,
            stopped: true,
        };
        assert_eq!(run.idle(), Some(stopped), "{script}");
        let exit = run.exit();
        assert!(exit.timed_out);
        assert_eq!((exit.exit_code, &exit.error), (None, &None));
        assert_eq!(run.output(false), "started\n");
    }
}

/// Longer than the idle limit without a word: the CPU time of the command is its progress, and
/// so is output without CPU time worth the name.
#[tokio::test]
async fn a_quiet_command_that_works_outlives_its_idle_limit() {
    let busy = "(while :; do :; done) & p=$!; sleep 4; kill $p; true";
    let talks = "for i in 1 2 3 4 5 6 7 8; do echo $i; sleep 0.5; done";
    for script in [busy, talks] {
        let mut req = sh(script);
        req.timeout_secs = 60;
        req.idle_timeout_secs = 2;
        let run = run(req, &[], true).await;
        assert_eq!(run.exit().exit_code, Some(0), "{script}");
        assert!(run.exit().duration_ms > 3000, "{script}");
        assert_eq!(run.idle().map(|idle| idle.stopped), Some(false), "{script}");
    }
}
