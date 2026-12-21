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
use prod_code_protocol::SearchHit;

fn resp(hits: Vec<SearchHit>) -> SearchResponse {
    SearchResponse {
        server_workspace_root: "/srv/ws".to_string(),
        hits,
        indexed_files: 120,
        indexed_declarations: 2400,
        took_ms: 7,
        error: None,
        dense: None,
        graph_fused: None,
        file_search_notes: None,
        skipped_languages: Vec::new(),
    }
}

#[test]
fn file_search_reports_locations_and_fallback_without_claiming_dense_search() {
    let mut result = resp(vec![]);
    result.file_search_notes = Some(vec!["text fallback".into()]);
    let empty = render(&result, "test");
    assert!(empty.contains("0 matching file(s)") && empty.contains("text fallback"));
    result.hits.push(SearchHit {
        file: "guide.md".into(),
        line: 7,
        kind: "file".into(),
        name: String::new(),
        signature: "matching text".into(),
        container: None,
        doc: String::new(),
        score: None,
        rank_reasons: Some(vec!["full text".into()]),
    });
    let text = render(&result, "test");
    assert!(
        text.contains("guide.md:7") && text.contains("matching text") && text.contains("full text")
    );
    assert!(!text.contains("dense"));
}

#[test]
fn renders_hits_best_first_with_their_doc() {
    let text = render(
        &resp(vec![SearchHit {
            file: "src/place.rs".into(),
            line: 42,
            kind: "function".into(),
            name: "place".into(),
            container: Some("ServerState".into()),
            signature: "pub fn place(&self, name: &str) -> Option<Node>".into(),
            doc: "Decides which node runs a workspace.".into(),
            score: None,
            rank_reasons: None,
        }]),
        "which node runs a workspace",
    );
    assert!(
        text.contains("1. [function] ServerState::place  src/place.rs:42"),
        "{text}"
    );
    assert!(
        text.contains("Decides which node runs a workspace."),
        "{text}"
    );
    assert!(text.contains("2400 declarations, 120 files"), "{text}");
}

#[test]
fn renders_hits_with_attribution_and_graph_fusion() {
    let mut r = resp(vec![SearchHit {
        file: "src/search.rs".into(),
        line: 112,
        kind: "struct".into(),
        name: "WorkspaceIndex".into(),
        container: None,
        signature: "pub struct WorkspaceIndex".into(),
        doc: "Primary workspace declaration index.".into(),
        score: Some("0.0385".into()),
        rank_reasons: Some(vec![
            "lexical: matched 'workspace'".into(),
            "graph: struct in-degree 12 (centrality 1.76)".into(),
        ]),
    }]);
    r.graph_fused = Some(true);
    let text = render(&r, "workspace index");
    assert!(text.contains("lexical and typed graph only"), "{text}");
    assert!(text.contains("attribution [score 0.0385]: lexical: matched 'workspace'; graph: struct in-degree 12 (centrality 1.76)"), "{text}");
}

#[test]
fn says_why_an_empty_result_is_empty() {
    let text = render(&resp(Vec::new()), "kubernetes ingress");
    assert!(
        text.contains("no declaration matches `kubernetes ingress`"),
        "{text}"
    );
    assert!(text.contains("lexical only"), "{text}");
    let mut partial = resp(Vec::new());
    partial.dense = Some(prod_code_protocol::DenseStatus {
        used: false,
        embedded: 0,
        embedding: true,
    });
    let text = render(&partial, "kubernetes ingress");
    assert!(
        text.contains("ranked by words only; 0 of 2400 declarations embedded so far"),
        "{text}"
    );
    partial.dense = Some(prod_code_protocol::DenseStatus {
        used: true,
        embedded: 2400,
        embedding: true,
    });
    assert!(render(&partial, "q").contains("ranked by words and by meaning)"));
    partial.dense = Some(prod_code_protocol::DenseStatus {
        used: true,
        embedded: 1200,
        embedding: true,
    });
    assert!(render(&partial, "q").contains("by meaning; 1200 of 2400"));
    // The model for declarations failed to load: no background progress is promised (#1485).
    partial.dense = Some(prod_code_protocol::DenseStatus {
        used: true,
        embedded: 1200,
        embedding: false,
    });
    let text = render(&partial, "q");
    assert!(text.contains("1200 of 2400"), "{text}");
    assert!(text.contains("no more are being embedded"), "{text}");
    assert!(!text.contains("in the background"), "{text}");
}

#[test]
fn notes_the_skipped_languages_of_a_zero_hit_answer() {
    let mut r = resp(Vec::new());
    r.skipped_languages = vec![
        prod_code_protocol::SkippedLanguage {
            language: "kotlin".into(),
            files: 3,
        },
        prod_code_protocol::SkippedLanguage {
            language: "csharp".into(),
            files: 1,
        },
    ];
    let text = render(&r, "http retry");
    assert!(
        text.contains("no declaration matches `http retry`"),
        "{text}"
    );
    assert!(text.contains("3 kotlin files, 1 csharp file"), "{text}");
    assert!(text.contains("may be missing coverage"), "{text}");
}

#[test]
fn adds_no_coverage_note_over_indexed_files() {
    let text = render(&resp(Vec::new()), "http retry");
    assert!(!text.contains("Not indexed"), "{text}");
    assert!(text.ends_with("lexical only: the gateway has no embedding model, so a question sharing no words with the code or its comments finds nothing)."), "{text}");
}

#[test]
fn renders_a_hit_without_a_container_or_a_doc() {
    let text = render(
        &resp(vec![SearchHit {
            file: "src/free.rs".into(),
            line: 3,
            kind: "function".into(),
            name: "free_fn".into(),
            container: None,
            signature: "pub fn free_fn()".into(),
            doc: String::new(),
            score: None,
            rank_reasons: None,
        }]),
        "free function",
    );
    // No `Container::` prefix, and no doc line under the signature.
    assert!(
        text.contains(" 1. [function] free_fn  src/free.rs:3\n"),
        "{text}"
    );
    assert!(text.trim_end().ends_with("pub fn free_fn()"), "{text}");
}

#[tokio::test]
async fn refuses_an_empty_query_without_reaching_the_network() {
    let unreachable: SocketAddr = "127.0.0.1:1".parse().unwrap();
    let root = std::env::temp_dir();
    let err = search(unreachable, &root, "   ", 0, None)
        .await
        .expect_err("an empty query is refused");
    assert!(format!("{err:#}").contains("empty query"));
}
