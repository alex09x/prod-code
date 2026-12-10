/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::translator::PathTranslator;
use super::uri::{file_uri, file_uri_path, uri_or_path};
use std::path::Path;

#[test]
fn test_path_and_uri_translation() {
    let translator = PathTranslator::new("/work/client/my-app", "/srv/prod-code/workspaces/my-app");

    let server_path = translator.to_server_path("/work/client/my-app/src/main.rs");
    assert_eq!(server_path, "/srv/prod-code/workspaces/my-app/src/main.rs");

    let client_path = translator.to_client_path("/srv/prod-code/workspaces/my-app/src/main.rs");
    assert_eq!(client_path, "/work/client/my-app/src/main.rs");

    let client_uri = "file:///work/client/my-app/src/lib.rs";
    let server_uri = translator.to_server_uri(client_uri);
    assert_eq!(
        server_uri,
        "file:///srv/prod-code/workspaces/my-app/src/lib.rs"
    );

    let roundtrip_uri = translator.to_client_uri(&server_uri);
    assert_eq!(roundtrip_uri, client_uri);
}

#[test]
fn test_lsp_json_translation() {
    let translator = PathTranslator::new("/work/client/my-app", "/srv/prod-code/workspaces/my-app");

    let client_lsp = r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///work/client/my-app/src/main.rs","text":"fn main() {}"}}}"#;
    let server_lsp = translator.translate_lsp_to_server(client_lsp);
    assert!(server_lsp.contains("file:///srv/prod-code/workspaces/my-app/src/main.rs"));
    assert!(!server_lsp.contains("/work/client"));

    let restored_lsp = translator.translate_lsp_to_client(&server_lsp);
    assert_eq!(json(&restored_lsp), json(client_lsp));
}

#[test]
fn a_payload_with_nothing_to_map_passes_through_byte_for_byte() {
    let raw = r#"{"jsonrpc":"2.0","id":7,"result":{"z":1,"a":"é"}}"#;
    assert_eq!(app().translate_lsp_to_client(raw), raw);
}

#[test]
fn a_payload_that_is_not_json_is_not_rewritten() {
    let raw = r#"{"uri":"file:///work/client/app/src/lib.rs","text":"/work/client/app""#;
    let t = app();
    assert_eq!(t.translate_lsp_to_server(raw), raw);
    assert!(t.try_translate_lsp_to_server(raw).is_err());
    assert!(t.try_translate_lsp_to_client("not json").is_err());
}

#[test]
fn workspace_edit_keys_resource_operations_and_command_arguments_are_mapped() {
    let edit = serde_json::json!({ "jsonrpc": "2.0", "id": 8, "result": {
        "changes": { "file:///srv/ws/app/src/a.rs": [] },
        "documentChanges": [
            { "kind": "rename", "oldUri": "file:///srv/ws/app/src/old.rs", "newUri": "file:///srv/ws/app/src/new.rs" },
            { "kind": "create", "uri": "file:///srv/ws/app/src/fresh.rs" },
            { "textDocument": { "uri": "file:///srv/ws/app/src/b.rs", "version": null },
              "edits": [ { "range": {}, "newText": "file:///srv/ws/app/src/b.rs" } ] }
        ],
        "command": { "title": "Run /srv/ws/app", "command": "rust-analyzer.runSingle", "arguments": [
            "file:///srv/ws/app/src/main.rs",
            { "cwd": "/srv/ws/app", "workspaceRoot": "/srv/ws/app/", "cargoArgs": ["--manifest-path", "/srv/ws/app/Cargo.toml"] }
        ] }
    } });
    let back = json(&app().translate_lsp_to_client(&edit.to_string()));
    let r = &back["result"];
    assert!(
        r["changes"]
            .get("file:///work/client/app/src/a.rs")
            .is_some()
    );
    assert_eq!(r["changes"].as_object().unwrap().len(), 1);
    let dc = &r["documentChanges"];
    assert_eq!(dc[0]["oldUri"], "file:///work/client/app/src/old.rs");
    assert_eq!(dc[0]["newUri"], "file:///work/client/app/src/new.rs");
    assert_eq!(dc[1]["uri"], "file:///work/client/app/src/fresh.rs");
    assert_eq!(
        dc[2]["textDocument"]["uri"],
        "file:///work/client/app/src/b.rs"
    );
    assert_eq!(dc[2]["edits"][0]["newText"], "file:///srv/ws/app/src/b.rs");
    let args = &r["command"]["arguments"];
    assert_eq!(args[0], "file:///work/client/app/src/main.rs");
    assert_eq!(args[1]["cwd"], "/work/client/app");
    assert_eq!(args[1]["workspaceRoot"], "/work/client/app/");
    assert_eq!(args[1]["cargoArgs"][1], "/work/client/app/Cargo.toml");
    assert_eq!(r["command"]["title"], "Run /srv/ws/app");
}

#[test]
fn external_sources_and_other_schemes_are_left_alone() {
    let t = app();
    for uri in [
        "file:///opt/dev/.cargo/registry/src/index/serde-1.0.0/src/lib.rs",
        "file:///srv/ws/app2/src/lib.rs",
        "untitled:Untitled-1",
        "https://docs.rs/serde",
        "jar:file:///srv/ws/app/lib.jar!/A.class",
        "file://build-host/srv/ws/app/src/lib.rs",
    ] {
        assert_eq!(t.to_client_uri(uri), uri);
    }
    assert_eq!(
        t.to_client_path("relative/srv/ws/app"),
        "relative/srv/ws/app"
    );
    let empty = PathTranslator::new("", "/srv/ws/app");
    assert_eq!(empty.to_server_path("/etc/hosts"), "/etc/hosts");
    assert_eq!(
        empty.to_server_uri("file:///etc/hosts"),
        "file:///etc/hosts"
    );
    assert_eq!(empty.to_client_path("/srv/ws/app/a.rs"), "/srv/ws/app/a.rs");
    assert_eq!(
        empty.to_client_uri("file:///srv/ws/app/a.rs"),
        "file:///srv/ws/app/a.rs"
    );
}

#[test]
fn roots_with_trailing_separators_map_like_those_without() {
    let t = PathTranslator::new("/work/client/app/", "/srv/ws/app//");
    assert_eq!(
        t.to_server_path("/work/client/app/src/x.rs"),
        "/srv/ws/app/src/x.rs"
    );
    assert_eq!(t.to_server_path("/work/client/app"), "/srv/ws/app");
    assert_eq!(t.to_server_path("/work/client/app2"), "/work/client/app2");
    assert_eq!(
        t.to_server_uri("file:///work/client/app/"),
        "file:///srv/ws/app/"
    );
    let root = PathTranslator::new("/", "/srv/ws/app");
    assert_eq!(root.to_server_path("/a/b.rs"), "/srv/ws/app/a/b.rs");
    assert_eq!(root.to_client_path("/srv/ws/app/a/b.rs"), "/a/b.rs");
    assert_eq!(root.to_client_path("/srv/ws/app"), "/");
    assert_eq!(
        root.to_server_uri("file:///a/b.rs"),
        "file:///srv/ws/app/a/b.rs"
    );
    assert_eq!(root.to_server_uri("file:///"), "file:///srv/ws/app/");
    assert_eq!(
        root.to_client_uri("file:///srv/ws/app/a/b.rs"),
        "file:///a/b.rs"
    );
    assert_eq!(root.to_client_uri("file:///srv/ws/app"), "file:///");
    assert_eq!(
        root.to_client_uri("file:///srv/ws/app?query#fragment"),
        "file:///?query#fragment"
    );
}

#[test]
fn special_characters_in_the_root_round_trip_as_uris() {
    let client = "/work/client/my app #1/100%41 ü";
    let server = "/srv/ws/my app #1";
    let t = PathTranslator::new(client, server);
    let file = Path::new(client).join("src/ä b#%.rs");
    let client_uri = file_uri(&file);
    assert_eq!(
        client_uri,
        "file:///work/client/my%20app%20%231/100%2541%20%C3%BC/src/%C3%A4%20b%23%25.rs"
    );
    let server_uri = t.to_server_uri(&client_uri);
    assert_eq!(
        file_uri_path(&server_uri).unwrap(),
        Path::new(server).join("src/ä b#%.rs")
    );
    assert_eq!(t.to_client_uri(&server_uri), client_uri);
    assert_eq!(file_uri_path(&client_uri).unwrap(), file);

    // A peer that encodes the root another way still names the same directory.
    let odd = "file:///work/client/my%20app%20%231/100%2541%20u%CC%88/x.rs";
    assert_eq!(t.to_server_uri(odd), odd, "a different name, not the root");
    let lower = "file:///work/client/my%20app%20%231/100%2541%20%c3%bc/x.rs";
    assert_eq!(
        t.to_server_uri(lower),
        "file:///srv/ws/my%20app%20%231/x.rs"
    );
    let host = "file://localhost/work/client/my%20app%20%231/100%2541%20%C3%BC/x.rs";
    assert_eq!(t.to_server_uri(host), "file:///srv/ws/my%20app%20%231/x.rs");
}

#[test]
fn uris_decode_once_and_plain_paths_not_at_all() {
    assert_eq!(
        file_uri_path("file:///tmp/100%2541.rs").unwrap(),
        Path::new("/tmp/100%41.rs")
    );
    assert_eq!(uri_or_path("/tmp/100%41.rs"), Path::new("/tmp/100%41.rs"));
    assert_eq!(
        uri_or_path("file:///tmp/a%20b%23c.rs"),
        Path::new("/tmp/a b#c.rs")
    );
    assert_eq!(uri_or_path("untitled:x"), Path::new("untitled:x"));
    assert!(file_uri_path("https://example.com/a.rs").is_none());
    assert_eq!(file_uri(Path::new("rel/a.rs")), "file://rel/a.rs");
}

fn app() -> PathTranslator {
    PathTranslator::new("/work/client/app", "/srv/ws/app")
}

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn source_text_of_did_open_and_did_change_is_not_rewritten() {
    let source =
        "const ROOT: &str = \"/work/client/app\";\n// see file:///work/client/app/src/lib.rs\n";
    let open = serde_json::json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
        "textDocument": { "uri": "file:///work/client/app/src/lib.rs", "languageId": "rust", "version": 1, "text": source }
    } });
    let sent = json(&app().translate_lsp_to_server(&open.to_string()));
    assert_eq!(sent["params"]["textDocument"]["text"], source);
    assert_eq!(
        sent["params"]["textDocument"]["uri"],
        "file:///srv/ws/app/src/lib.rs"
    );

    let change = serde_json::json!({ "jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
        "textDocument": { "uri": "file:///work/client/app/src/lib.rs", "version": 2 },
        "contentChanges": [ { "text": source } ]
    } });
    let sent = json(&app().translate_lsp_to_server(&change.to_string()));
    assert_eq!(sent["params"]["contentChanges"][0]["text"], source);
}

#[test]
fn edit_text_and_documentation_from_the_server_are_not_rewritten() {
    let edit = serde_json::json!({ "jsonrpc": "2.0", "id": 3, "result": { "changes": {
        "file:///srv/ws/app/src/lib.rs": [ { "range": { "start": { "line": 0, "character": 0 },
            "end": { "line": 0, "character": 3 } }, "newText": "\"/srv/ws/app/data\"" } ]
    } } });
    let back = json(&app().translate_lsp_to_client(&edit.to_string()));
    let changes = back["result"]["changes"].as_object().unwrap();
    let (uri, edits) = changes.iter().next().unwrap();
    assert_eq!(uri, "file:///work/client/app/src/lib.rs");
    assert_eq!(edits[0]["newText"], "\"/srv/ws/app/data\"");

    let hover = serde_json::json!({ "jsonrpc": "2.0", "id": 4, "result": {
        "contents": { "kind": "markdown", "value": "Reads /srv/ws/app/config.toml" }
    } });
    let back = json(&app().translate_lsp_to_client(&hover.to_string()));
    assert_eq!(
        back["result"]["contents"]["value"],
        "Reads /srv/ws/app/config.toml"
    );
}

#[test]
fn a_sibling_root_sharing_the_prefix_is_not_mapped() {
    let t = app();
    assert_eq!(
        t.to_server_path("/work/client/app2/src/main.rs"),
        "/work/client/app2/src/main.rs"
    );
    assert_eq!(
        t.to_server_uri("file:///work/client/app-old/src/main.rs"),
        "file:///work/client/app-old/src/main.rs"
    );
    assert_eq!(t.to_server_path("/work/client/app"), "/srv/ws/app");
    let refs = serde_json::json!({ "jsonrpc": "2.0", "id": 5, "method": "textDocument/references", "params": {
        "textDocument": { "uri": "file:///work/client/app2/src/lib.rs" },
        "position": { "line": 0, "character": 0 }
    } });
    let sent = json(&t.translate_lsp_to_server(&refs.to_string()));
    assert_eq!(
        sent["params"]["textDocument"]["uri"],
        "file:///work/client/app2/src/lib.rs"
    );
}

#[test]
fn inlay_label_locations_are_mapped_while_label_text_stays_verbatim() {
    let input = serde_json::json!({"result": [{"label": [{
        "value": "/srv/ws/app/type",
        "tooltip": {"kind": "markdown", "value": "file:///srv/ws/app/type"},
        "location": {"uri": "file:///srv/ws/app/src/lib.rs", "range": {}},
        "command": {"title": "/srv/ws/app/title", "command": "open", "arguments": ["file:///srv/ws/app/src/lib.rs"]}
    }]}]});
    let output = json(&app().translate_lsp_to_client(&input.to_string()));
    let label = &output["result"][0]["label"][0];
    assert_eq!(label["value"], "/srv/ws/app/type");
    assert_eq!(label["tooltip"]["value"], "file:///srv/ws/app/type");
    assert_eq!(label["command"]["title"], "/srv/ws/app/title");
    assert_eq!(
        label["location"]["uri"],
        "file:///work/client/app/src/lib.rs"
    );
    assert_eq!(
        label["command"]["arguments"][0],
        "file:///work/client/app/src/lib.rs"
    );
}

/// #1523: a client on Windows names its workspace `C:\repo`, its files with either separator,
/// and its URIs `file:///C:/repo/…` (VS Code writes `file:///c%3A/repo/…`). They map to the
/// node's POSIX copy and back.
#[test]
fn a_windows_drive_root_maps_to_the_server_and_back() {
    let t = PathTranslator::new(r"C:\repo", "/srv/ws/repo");
    assert_eq!(
        t.to_server_path(r"C:\repo\src\main.rs"),
        "/srv/ws/repo/src/main.rs"
    );
    assert_eq!(
        t.to_server_path("C:/repo/src/main.rs"),
        "/srv/ws/repo/src/main.rs"
    );
    assert_eq!(
        t.to_server_path(r"c:\Repo\src\main.rs"),
        "/srv/ws/repo/src/main.rs"
    );
    assert_eq!(t.to_server_path(r"C:\repo"), "/srv/ws/repo");
    assert_eq!(
        t.to_client_path("/srv/ws/repo/src/main.rs"),
        r"C:\repo\src\main.rs"
    );

    assert_eq!(
        t.to_server_uri("file:///C:/repo/src/main.rs"),
        "file:///srv/ws/repo/src/main.rs"
    );
    assert_eq!(
        t.to_server_uri("file:///c%3A/repo/src/a%20b.rs#L3"),
        "file:///srv/ws/repo/src/a%20b.rs#L3"
    );
    assert_eq!(
        t.to_client_uri("file:///srv/ws/repo/src/a%20b.rs"),
        "file:///C:/repo/src/a%20b.rs"
    );
    assert_eq!(t.to_client_uri("file:///srv/ws/repo/"), "file:///C:/repo/");

    // A sibling sharing the prefix, another drive, and a file outside stay as they were.
    assert_eq!(t.to_server_path(r"C:\repo2\x.rs"), r"C:\repo2\x.rs");
    assert_eq!(t.to_server_path(r"D:\repo\x.rs"), r"D:\repo\x.rs");
    assert_eq!(
        t.to_server_uri("file:///C:/other/x.rs"),
        "file:///C:/other/x.rs"
    );
    assert_eq!(
        t.to_client_uri("file:///opt/u/.cargo/registry/x.rs"),
        "file:///opt/u/.cargo/registry/x.rs"
    );

    // Inside an LSP message, as the session translates them.
    let to_server = t.translate_lsp_to_server(
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///c%3A/repo/src/lib.rs","text":"C:\\repo stays"}}}"#,
    );
    assert!(
        to_server.contains(r#""uri":"file:///srv/ws/repo/src/lib.rs""#),
        "{to_server}"
    );
    assert!(
        to_server.contains(r#""text":"C:\\repo stays""#),
        "{to_server}"
    );
}
