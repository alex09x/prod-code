/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::process::Command;

#[test]
fn doctor_requires_one_explicit_host_before_discovery() {
    for args in [
        vec![],
        vec!["--remote", "auto"],
        vec!["--remote", "127.0.0.1:9,127.0.0.1:1"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_prod-code"))
            .env("PROD_CODE_REMOTE", "127.0.0.1:9")
            .arg("doctor")
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(message.contains("one explicit --remote"), "{message}");
    }
}
