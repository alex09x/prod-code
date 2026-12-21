// prod-code — Ordering file candidates with explicit query context
// Copyright (c) 2026 Alexander Panasenko
// Contact: alex@prod.codes
// Author: https://prod.codes/about/
// Project: https://github.com/alex09x/prod-code
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Candidate file ordering on a fixed, unique, best-first list.
//! Expects a stable snapshot and already-parsed query fields.
mod signals;
use serde_json::Value;
use signals::{Evidence, Query};
use std::collections::HashMap;
const DEPTH: usize = 100;

fn eligible(q: &Value) -> bool {
    let present = |key: &str| {
        q.get(key)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty())
    };
    if present("given_file") || present("review_comment") {
        return false;
    }
    present("failure_excerpt")
        || present("anchor_file")
        || present("changed_file")
        || q.get("implementation_files")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|v| v.as_str().is_some_and(|s| !s.is_empty())))
}
fn order(q: &Query, features: &[Evidence]) -> Vec<usize> {
    let max = |f: fn(&Evidence) -> f64| features.iter().map(f).fold(1e-8, f64::max);
    let (mx, mp, ml, md) = (
        max(|x| x.lexical),
        max(|x| x.path),
        max(|x| x.link),
        max(|x| x.location),
    );
    let use_links = q.trace || (!q.delta.is_empty() && !q.tests);
    let scores: Vec<_> = features
        .iter()
        .enumerate()
        .map(|(j, x)| {
            let relevance = if use_links {
                1.7 * (x.link / ml).sqrt() + 0.55 * x.location / md + 0.5 * x.path / mp
            } else {
                1.45 * (x.lexical / mx).sqrt() + 0.45 * x.path / mp
            };
            let tests = if q.tests && x.istest {
                1.5
            } else if q.trace && x.istest {
                -0.9
            } else {
                0.
            };
            relevance + tests - ((5 + j) as f64).ln()
        })
        .collect();
    let mut ix: Vec<_> = (0..features.len()).collect();
    let head = if q.trace { 0 } else { ix.len().min(5) };
    ix[head..].sort_by(|&a, &b| scores[b].total_cmp(&scores[a]));
    ix
}
/// Returns true when a permutation was applied. The caller retains every input path.
/// Missing texts and unknown payloads fall back to the incoming order.
pub fn rerank(input: &Value, docs: &HashMap<String, String>, paths: &mut [String]) -> bool {
    if !eligible(input) || paths.len() < 2 {
        return false;
    }
    let n = paths.len().min(DEPTH);
    let head = &mut paths[..n];
    if head.iter().any(|p| !docs.contains_key(p)) {
        return false;
    }
    let q = Query::new(input, docs);
    if !q.trace && q.anchors.is_empty() {
        return false;
    }
    let ix = order(&q, &q.features(head, docs));
    if ix.iter().copied().eq(0..ix.len()) {
        return false;
    }
    let mut old: Vec<_> = head.iter_mut().map(std::mem::take).collect();
    for (slot, id) in head.iter_mut().zip(ix) {
        *slot = std::mem::take(&mut old[id]);
    }
    true
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn missing_text_does_not_remove_or_reorder() {
        let mut p = vec!["a".to_owned(), "b".to_owned()];
        let before = p.clone();
        assert!(!rerank(
            &json!({"failure_excerpt":"a"}),
            &HashMap::new(),
            &mut p
        ));
        assert_eq!(p, before);
    }
    #[test]
    fn only_supported_evidence_triggers_sorting() {
        assert!(!eligible(&json!({"intent":"find the connection error"})));
        assert!(!eligible(
            &json!({"review_comment":"why?","anchor_file":"foo.rs"})
        ));
        assert!(!eligible(
            &json!({"changed_file":null,"implementation_files":[]})
        ));
        assert!(eligible(&json!({"anchor_file":"src/lib.rs"})));
        assert!(eligible(&json!({"failure_excerpt":"timeout"})));
    }
    #[test]
    fn preserves_set_top_five_and_tail() {
        let mut p: Vec<_> = (0..130).map(|j| format!("src/{j}.rs")).collect();
        let mut docs: HashMap<_, _> = p.iter().map(|s| (s.clone(), "".to_string())).collect();
        docs.insert(p[12].clone(), "fn reconnect_handler(){}".into());
        let before = p.clone();
        let input = json!({"changed_file":"src/1.rs","pr_title":"reconnect_handler"});
        assert!(rerank(&input, &docs, &mut p));
        assert_eq!(p[..5], before[..5]);
        assert_eq!(p[100..], before[100..]);
        let mut original = before;
        original.sort();
        p.sort();
        assert_eq!(p, original);
    }
}
