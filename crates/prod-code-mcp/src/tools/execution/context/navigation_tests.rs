/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::resolve_workspace_root;
use prod_code_testkit::Workspace;
use serde_json::json;

#[test]
fn interactive_definition_limits_apply_to_the_selected_project() {
    let ts = Workspace::new(&[("package.json", "{}"), ("app.ts", "export function f() {}")]);
    for mut args in [
        json!({"symbol": "Writer::#emit"}),
        json!({"symbols": ["Writer", "Writer::#emit"]}),
        json!({"path": "app.ts", "line": 1, "character": 3}),
    ] {
        resolve_workspace_root(&ts.root(), "code_definition", &mut args).unwrap();
        assert_eq!(args["budget_ms"], 6000);
    }
    let mut explicit = json!({"symbol":"Writer", "timeout_secs":30});
    resolve_workspace_root(&ts.root(), "code_definition", &mut explicit).unwrap();
    assert!(explicit.get("budget_ms").is_none());
}
