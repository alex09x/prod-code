// prod-code — Weighted file terms, path evidence and identifier overlap
// Copyright (c) 2026 Alexander Panasenko
// Contact: alex@prod.codes
// Author: https://prod.codes/about/
// Project: https://github.com/alex09x/prod-code
// SPDX-License-Identifier: MIT OR Apache-2.0
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Keep the original identifier as well as its parts. Long runs in generated
/// sources and numeric trace offsets make poor posting keys.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|s| s.len() >= 3 && s.len() < 96 && s.bytes().any(|b| b.is_ascii_alphabetic()))
}
fn parts(text: &str) -> Vec<String> {
    let mut result = vec![];
    for s in text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|v| v.len() >= 2)
    {
        let mut a = 0;
        let b = s.as_bytes();
        for i in 1..b.len() {
            if b[i].is_ascii_uppercase()
                && (b[i - 1].is_ascii_lowercase()
                    || (i + 1 < b.len()
                        && b[i + 1].is_ascii_lowercase()
                        && b[i - 1].is_ascii_uppercase()))
            {
                if i - a >= 2 {
                    result.push(s[a..i].to_ascii_lowercase())
                }
                a = i;
            }
        }
        if b.len() - a >= 2 {
            result.push(s[a..].to_ascii_lowercase())
        }
    }
    result
}
fn stop(x: &str) -> bool {
    matches!(
        x,
        "that"
            | "with"
            | "this"
            | "from"
            | "should"
            | "which"
            | "the"
            | "and"
            | "for"
            | "not"
            | "have"
            | "can"
            | "are"
            | "was"
            | "will"
            | "github"
            | "com"
            | "test"
            | "tests"
            | "src"
            | "func"
            | "function"
            | "return"
            | "let"
            | "var"
            | "new"
            | "import"
            | "pub"
            | "const"
            | "default"
            | "def"
            | "self"
            | "true"
            | "false"
            | "null"
            | "string"
            | "type"
            | "use"
            | "file"
            | "files"
            | "code"
            | "error"
            | "fail"
            | "failed"
            | "failure"
            | "https"
            | "std"
            | "mod"
            | "main"
            | "lib"
            | "line"
    )
}
fn interesting(x: &str) -> bool {
    x.len() > 3 && !stop(x)
}
fn norm(s: &str) -> String {
    let stem = Path::new(s)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    stem.trim_start_matches("test_")
        .trim_end_matches("_test")
        .trim_end_matches(".test")
        .trim_end_matches(".spec")
        .trim_end_matches("tests")
        .trim_end_matches("test")
        .to_string()
}
pub fn test(p: &str) -> bool {
    let s = p.to_ascii_lowercase();
    s.split(['/', '.', '-', '_'])
        .any(|x| matches!(x, "test" | "tests" | "spec" | "specs" | "testing"))
        || s.ends_with("test.java")
        || s.ends_with("tests.java")
}
pub fn ordered(score: &[f64], n: usize) -> Vec<usize> {
    let mut v: Vec<_> = (0..score.len()).filter(|&i| score[i] > 0.).collect();
    v.sort_by(|&a, &b| score[b].total_cmp(&score[a]));
    v.truncate(n);
    v
}
pub fn fuse(n: usize, inputs: &[(&[usize], f64)], k: f64) -> Vec<usize> {
    let mut scores = vec![0.; n];
    for &(l, w) in inputs {
        for (i, &j) in l.iter().enumerate() {
            scores[j] += w / (k + 1. + i as f64);
        }
    }
    ordered(&scores, n)
}
pub struct Index {
    pub files: Vec<String>,
    pub ids: HashMap<String, usize>,
    post: HashMap<String, Vec<(usize, u32)>>,
    len: Vec<f64>,
    stems: Vec<String>,
    tests: Vec<bool>,
}
impl Index {
    pub fn build(docs: &[(String, String)]) -> Self {
        let files: Vec<_> = docs.iter().map(|x| x.0.clone()).collect();
        let ids = files
            .iter()
            .enumerate()
            .map(|(i, x)| (x.clone(), i))
            .collect();
        let stems = files.iter().map(|s| norm(s)).collect();
        let tests = files.iter().map(|s| test(s)).collect();
        let mut post: HashMap<String, Vec<(usize, u32)>> = HashMap::new();
        let mut len = vec![];
        for (i, (path, text)) in docs.iter().enumerate() {
            let mut counts = HashMap::new();
            for raw in words(text) {
                let x = raw.to_ascii_lowercase();
                if stop(&x) {
                    continue;
                }
                *counts.entry(x).or_insert(0u32) += 1;
                if raw.contains('_') || raw.bytes().skip(1).any(|c| c.is_ascii_uppercase()) {
                    for w in parts(raw) {
                        if interesting(&w) {
                            *counts.entry(w).or_default() += 1;
                        }
                    }
                }
            }
            len.push((text.len() as f64 / 3500.).sqrt().clamp(0.3, 3.));
            for term in parts(path) {
                if !stop(&term) {
                    *counts.entry(term).or_default() += 6;
                }
            }
            for (k, v) in counts {
                post.entry(k).or_default().push((i, v));
            }
        }
        Self {
            files,
            ids,
            post,
            len,
            stems,
            tests,
        }
    }
    fn add(&self, terms: &mut HashMap<String, f64>, text: &str, weight: f64) {
        for token in words(text).take(700) {
            let t = token.to_ascii_lowercase();
            if stop(&t) {
                continue;
            }
            let special =
                token.contains('_') || token.bytes().skip(1).any(|c| c.is_ascii_uppercase());
            let bump = if special { 2.5 } else { 1. };
            let score = terms.entry(t).or_default();
            *score = score.max(weight * bump);
            for sub in parts(token) {
                if interesting(&sub) {
                    let v = terms.entry(sub).or_default();
                    *v = v.max(weight * 0.75);
                }
            }
        }
    }
    /// Score words, rare identifiers shared with an anchor, and path evidence
    /// independently. Only files in this snapshot can act as anchors.
    pub fn score(
        &self,
        docs: &HashMap<String, String>,
        q: &Value,
    ) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
        let get = |k: &str| q[k].as_str().unwrap_or("");
        let mut terms = HashMap::new();
        let mut anchors: Vec<_> = ["anchor_file", "given_file", "changed_file"]
            .iter()
            .filter_map(|k| q[*k].as_str())
            .collect();
        if let Some(a) = q["implementation_files"].as_array() {
            anchors.extend(a.iter().filter_map(Value::as_str));
        }
        for (k, w) in [
            ("pr_title", 3.),
            ("review_comment", 3.),
            ("intent", 2.),
            ("pr_body", 0.7),
            ("command", 1.),
        ] {
            self.add(&mut terms, get(k), w);
        }
        for k in ["diff_hunk_context", "anchor_diff"] {
            for l in get(k).lines() {
                self.add(
                    &mut terms,
                    l,
                    if l.starts_with(['+', '-']) { 1.8 } else { 0.35 },
                );
            }
        }
        let trace = get("failure_excerpt");
        let mut refs = Vec::new();
        for l in trace
            .lines()
            .filter(|l| !l.contains("downloading") && !l.contains("Compiling "))
        {
            self.add(
                &mut terms,
                l,
                if l.contains("FAIL") || l.contains("Error") || l.contains("undefined") {
                    2.
                } else {
                    0.7
                },
            );
            for token in l.split(|c: char| !c.is_ascii_alphanumeric() && !"_./-".contains(c)) {
                if matches!(
                    token.rsplit('.').next(),
                    Some("go" | "rs" | "java" | "py" | "ts" | "js" | "tsx")
                ) {
                    refs.push(token);
                }
            }
        }
        for a in &anchors {
            self.add(&mut terms, a, 2.5);
        }
        let mut aux = HashMap::new();
        for a in anchors.iter().take(5) {
            if let Some(&i) = self.ids.get(*a) {
                for raw in words(&docs[&self.files[i]]) {
                    if raw.contains('_') || raw.bytes().skip(1).any(|c| c.is_ascii_uppercase()) {
                        let key = raw.to_ascii_lowercase();
                        if let Some(v) = self.post.get(&key)
                            && (2..=24).contains(&v.len())
                        {
                            aux.insert(key, 1.);
                        }
                    }
                }
            }
        }
        let bm = |weights: HashMap<String, f64>| {
            let mut sorted: Vec<_> = weights.into_iter().collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            let mut score = vec![0.; docs.len()];
            for (term, w) in sorted {
                if let Some(v) = self.post.get(&term) {
                    let idf = ((docs.len() + 1) as f64 / (v.len() as f64 + 0.5)).ln();
                    for &(i, c) in v {
                        score[i] += w * idf * (c as f64) / (c as f64 + 0.7 + 0.6 * self.len[i]);
                    }
                }
            }
            score
        };
        let mut main = bm(terms);
        let mut related = bm(aux);
        let mut path = vec![0.; docs.len()];
        let names: Vec<_> = anchors
            .iter()
            .chain(&refs)
            .take(30)
            .map(|a| norm(a))
            .filter(|x| interesting(x))
            .collect();
        let explicit = get("changed_file_summary").contains("existing test file");
        let mut keys = HashSet::new();
        for k in ["pr_title", "review_comment", "intent"] {
            keys.extend(parts(get(k)));
        }
        for i in 0..docs.len() {
            let p = &self.files[i];
            let s = &self.stems[i];
            if !trace.is_empty() {
                if self.tests[i] {
                    main[i] *= 0.25;
                }
                for name in refs.iter().take(40) {
                    if *name == p
                        || name.ends_with(&format!("/{p}"))
                        || p.ends_with(&format!("/{name}"))
                    {
                        if !self.tests[i] {
                            main[i] += 65.;
                        }
                        path[i] += 4.;
                        break;
                    }
                }
            }
            if anchors.contains(&p.as_str()) {
                continue;
            }
            let leaf = parts(s);
            for a in &names {
                if a == s {
                    path[i] += 20.;
                } else if s.len() > 3 && (a.contains(s) || s.contains(a)) {
                    path[i] += 4.;
                }
            }
            path[i] += leaf
                .iter()
                .filter(|z| interesting(z) && keys.contains(*z))
                .count() as f64;
            if explicit && !self.tests[i] {
                path[i] *= 0.1;
                related[i] *= 0.2;
            }
        }
        (
            ordered(&main, 160),
            ordered(&related, 100),
            ordered(&path, 80),
        )
    }
    pub fn prioritize(&self, v: &mut [usize], q: &Value) {
        if q["changed_file_summary"]
            .as_str()
            .is_some_and(|x| x.contains("existing test file"))
        {
            v.sort_by_key(|&i| !self.tests[i])
        }
    }
}
