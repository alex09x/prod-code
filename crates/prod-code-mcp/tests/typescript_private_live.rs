/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::net::SocketAddr;

/// Run with a source-built gateway and its real TypeScript language server.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires PROD_CODE_LIVE_GATEWAY pointing to a source-built gateway with TypeScript support"]
async fn definition_finds_ecmascript_private_methods_in_their_class() {
    let addr: SocketAddr = std::env::var("PROD_CODE_LIVE_GATEWAY")
        .expect("set PROD_CODE_LIVE_GATEWAY")
        .parse()
        .expect("gateway address");
    let dir = tempfile::Builder::new()
        .prefix("ts-private-live-")
        .tempdir()
        .unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::write(root.join("package.json"), "{\"name\":\"ts-private-live\"}").unwrap();
    std::fs::write(
        root.join("index.ts"),
        "class Alpha {\n  #run() { return 'alpha'; }\n  publicRun() { return this.#run(); }\n}\nclass Beta {\n  #run() { return 'beta'; }\n}\n",
    )
    .unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&root)
            .status()
            .unwrap()
    };
    assert!(git(&["init", "-q"]).success());
    assert!(git(&["add", "-A"]).success());
    assert!(
        git(&[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=test",
            "commit",
            "-qm",
            "fixture"
        ])
        .success()
    );

    for (symbol, expected) in [
        ("Alpha::#run", "alpha"),
        ("Beta::#run", "beta"),
        ("Alpha::publicRun", "publicRun"),
    ] {
        let mut answer = String::new();
        for _ in 0..60 {
            let result = prod_code_mcp::tools::execute_tool(
                addr,
                &root,
                "code_definition",
                serde_json::json!({"symbol": symbol}),
            )
            .await;
            if let Ok(value) = result {
                answer = format!("{value:?}");
                if answer.contains(expected) {
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        assert!(answer.contains(expected), "{symbol}: {answer}");
    }
}
