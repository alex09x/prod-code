/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::super::search::{SearchResponse, SkippedLanguage};

#[test]
fn file_search_is_an_additive_wire_option() {
    use super::super::search::SearchRequest;
    let old = serde_json::json!({"client_workspace_root":"ws","query":"retry"});
    let mut req: SearchRequest = serde_json::from_value(old).unwrap();
    assert!(!req.files);
    assert!(serde_json::to_value(&req).unwrap().get("files").is_none());
    req.files = true;
    let decoded: SearchRequest =
        serde_json::from_slice(&serde_json::to_vec(&req).unwrap()).unwrap();
    assert_eq!(decoded, req);
    let mut resp = response(vec![]);
    assert!(
        serde_json::to_value(&resp)
            .unwrap()
            .get("file_search_notes")
            .is_none()
    );
    resp.file_search_notes = Some(vec![]);
    let decoded: SearchResponse =
        serde_json::from_slice(&serde_json::to_vec(&resp).unwrap()).unwrap();
    assert_eq!(decoded, resp);
}

fn response(skipped_languages: Vec<SkippedLanguage>) -> SearchResponse {
    SearchResponse {
        server_workspace_root: "/srv/w".into(),
        hits: Vec::new(),
        indexed_files: 0,
        indexed_declarations: 0,
        took_ms: 1,
        error: None,
        dense: None,
        graph_fused: Some(true),
        skipped_languages,
        file_search_notes: None,
    }
}

#[test]
fn skipped_languages_round_trip_and_stay_out_of_json_when_empty() {
    let empty = serde_json::to_string(&response(Vec::new())).expect("serialize");
    assert!(
        !empty.contains("skipped_languages"),
        "an empty list is absent: {empty}"
    );

    let with = response(vec![SkippedLanguage {
        language: "kotlin".into(),
        files: 3,
    }]);
    let encoded = serde_json::to_string(&with).expect("serialize");
    assert!(
        encoded.contains(r#""skipped_languages":[{"language":"kotlin","files":3}]"#),
        "{encoded}"
    );
    let decoded: SearchResponse = serde_json::from_str(&encoded).expect("deserialize");
    assert_eq!(decoded, with);
}

#[test]
fn a_payload_without_the_field_still_deserializes() {
    // A gateway from before the coverage note sends no `skipped_languages`.
    let old = r#"{
        "server_workspace_root": "/srv/w",
        "hits": [],
        "indexed_files": 2,
        "indexed_declarations": 9,
        "took_ms": 4,
        "graph_fused": true
    }"#;
    let decoded: SearchResponse = serde_json::from_str(old).expect("older payload");
    assert!(decoded.skipped_languages.is_empty());
    assert_eq!(decoded.indexed_files, 2);
}
