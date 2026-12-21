// prod-code — Extract ranking evidence from a bounded file shortlist
// Copyright (c) 2026 Alexander Panasenko
// Contact: alex@prod.codes
// Author: https://prod.codes/about/
// Project: https://github.com/alex09x/prod-code
// SPDX-License-Identifier: MIT OR Apache-2.0
use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn raw(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|x| x.len() >= 3 && x.len() < 96 && x.bytes().any(|c| c.is_ascii_alphabetic()))
}
fn stop(x: &str) -> bool {
    matches!(
        x,
        "the"
            | "with"
            | "for"
            | "and"
            | "self"
            | "this"
            | "that"
            | "are"
            | "not"
            | "have"
            | "has"
            | "use"
            | "from"
            | "was"
            | "what"
            | "can"
            | "any"
            | "would"
            | "should"
            | "error"
            | "file"
            | "files"
            | "return"
            | "none"
            | "false"
            | "true"
            | "null"
            | "string"
            | "type"
            | "let"
            | "mod"
            | "class"
            | "func"
            | "function"
            | "def"
            | "pub"
            | "test"
            | "tests"
            | "new"
            | "case"
            | "spec"
            | "main"
            | "index"
            | "src"
            | "lib"
            | "impl"
            | "const"
            | "static"
            | "import"
            | "default"
            | "into"
            | "add"
            | "some"
            | "get"
            | "set"
            | "assert"
            | "github"
            | "com"
            | "https"
            | "when"
            | "code"
            | "all"
            | "var"
            | "run"
            | "std"
            | "only"
            | "line"
            | "change"
            | "changes"
            | "value"
            | "name"
            | "data"
            | "result"
    )
}
fn pieces(text: &str) -> HashSet<String> {
    let mut res = HashSet::new();
    for s in text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|x| x.len() >= 3 && x.len() < 96)
    {
        let b = s.as_bytes();
        let mut a = 0;
        for i in 1..b.len() {
            if b[i].is_ascii_uppercase()
                && (b[i - 1].is_ascii_lowercase()
                    || (i + 1 < b.len()
                        && b[i + 1].is_ascii_lowercase()
                        && b[i - 1].is_ascii_uppercase()))
            {
                if i - a > 2 {
                    res.insert(s[a..i].to_ascii_lowercase());
                }
                a = i;
            }
        }
        if b.len() - a > 2 {
            res.insert(s[a..].to_ascii_lowercase());
        }
    }
    res.retain(|x| !stop(x) && x.bytes().any(|c| c.is_ascii_alphabetic()));
    res
}
fn leaf(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}
fn core(p: &str) -> String {
    let stem = leaf(p).split('.').next().unwrap().to_ascii_lowercase();
    stem.trim_start_matches("test_")
        .trim_end_matches("_test")
        .trim_end_matches("tests")
        .trim_end_matches("test")
        .replace(['-', '_'], "")
}
fn test(p: &str) -> bool {
    let l = p.to_ascii_lowercase();
    l.split(['/', '_', '.', '-']).any(|x| {
        matches!(
            x,
            "test" | "tests" | "testing" | "spec" | "specs" | "integration" | "e2e"
        )
    }) || l.ends_with("test.java")
        || l.ends_with("tests.java")
}
fn symbols(s: &str) -> HashSet<&str> {
    let calls: HashSet<_> = s
        .split('(')
        .filter_map(|s| {
            s.rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .next()
        })
        .collect();
    raw(s)
        .filter(|x| {
            x.len() >= 4
                && (x.contains('_')
                    || x.bytes().any(|c| c.is_ascii_uppercase())
                    || calls.contains(*x))
        })
        .collect()
}
#[derive(Clone, Default)]
pub struct Evidence {
    pub lexical: f64,
    pub path: f64,
    pub link: f64,
    pub location: f64,
    pub istest: bool,
}
pub struct Query {
    pub terms: HashMap<String, f64>,
    pub names: HashSet<String>,
    pub anchors: Vec<String>,
    pub delta: HashSet<String>,
    pub source: HashSet<String>,
    pub trace: bool,
    pub tests: bool,
}
impl Query {
    pub fn new(q: &Value, docs: &HashMap<String, String>) -> Self {
        let get = |x: &str| q[x].as_str().unwrap_or("");
        let mut anchors: Vec<_> = ["anchor_file", "given_file", "changed_file"]
            .iter()
            .filter_map(|x| q[*x].as_str().map(str::to_owned))
            .collect();
        if let Some(a) = q["implementation_files"].as_array() {
            anchors.extend(a.iter().filter_map(|x| x.as_str().map(str::to_owned)))
        }
        let diff = format!("{}\n{}", get("diff_hunk_context"), get("anchor_diff"));
        let mut delta = HashSet::new();
        let mut terms = HashMap::<String, f64>::new();
        let mut names = HashSet::new();
        let mut add = |s: &str, w: f64| {
            for term in raw(s).take(500) {
                let t = term.to_ascii_lowercase();
                if stop(&t) {
                    continue;
                }
                let mixed =
                    term.contains('_') || term.bytes().skip(1).any(|b| b.is_ascii_uppercase());
                let x = terms.entry(t).or_default();
                *x = x.max(w * if mixed { 2.4 } else { 1. });
            }
            for t in pieces(s) {
                let x = terms.entry(t.clone()).or_default();
                *x = x.max(w * 0.65);
                if w >= 2. {
                    names.insert(t);
                }
            }
        };
        for (k, w) in [
            ("pr_title", 2.4),
            ("intent", 2.),
            ("review_comment", 3.),
            ("pr_body", 0.65),
            ("command", 1.),
        ] {
            add(get(k), w)
        }
        for l in diff.lines() {
            if l.starts_with(['+', '-']) || l.starts_with("@@") {
                delta.extend(symbols(l).into_iter().map(str::to_owned));
                add(l, 1.8);
            } else {
                add(l, 0.35)
            }
        }
        let log = get("failure_excerpt");
        for l in log
            .lines()
            .filter(|l| !l.contains("downloading") && !l.contains("Compiling "))
        {
            add(
                l,
                if l.contains("FAIL") || l.contains("rror") || l.contains("undefined") {
                    2.5
                } else {
                    0.5
                },
            );
        }
        let mut source = HashSet::new();
        for p in &anchors {
            if let Some(s) = docs.get(p) {
                source.extend(symbols(s).into_iter().map(str::to_owned));
                if let Some(line) = q["line"].as_u64() {
                    let text = s
                        .lines()
                        .skip((line as usize).saturating_sub(8))
                        .take(15)
                        .collect::<Vec<_>>()
                        .join("\n");
                    delta.extend(symbols(&text).into_iter().map(str::to_owned));
                }
            }
        }
        Self {
            terms,
            names,
            anchors,
            delta,
            source,
            trace: !log.is_empty(),
            tests: get("changed_file_summary").contains("existing test file"),
        }
    }
    pub fn features(&self, files: &[String], docs: &HashMap<String, String>) -> Vec<Evidence> {
        let mut row = vec![Evidence::default(); files.len()];
        let mut matched = HashMap::<String, Vec<(usize, usize)>>::new();
        let mut refs = HashMap::<&str, Vec<usize>>::new();
        for (i, p) in files.iter().enumerate() {
            let s = &docs[p];
            let mut freq = HashMap::<String, usize>::new();
            let mut local = HashSet::new();
            let mut best = 0f64;
            for line in s.lines() {
                let mut line_score = 0.;
                for x in raw(line) {
                    let t = x.to_ascii_lowercase();
                    if let Some(w) = self.terms.get(&t) {
                        *freq.entry(t).or_default() += 1;
                        line_score += w;
                    }
                    if self.source.contains(x) || self.delta.contains(x) {
                        local.insert(x);
                    }
                }
                best = best.max(line_score);
            }
            for x in local {
                refs.entry(x).or_default().push(i)
            }
            for (k, v) in freq {
                matched.entry(k).or_default().push((i, v));
            }
            let stem = core(p);
            let leafparts = pieces(leaf(p));
            let parts = pieces(p);
            let istest = test(p);
            let mut path = 0f64;
            let mut location = 0.;
            for a in &self.anchors {
                if a == p {
                    continue;
                }
                let origin = core(a);
                let common = a
                    .split('/')
                    .zip(p.split('/'))
                    .take_while(|(x, y)| x == y)
                    .count();
                let same_dir = a.rsplit_once('/').map(|v| v.0) == p.rsplit_once('/').map(|v| v.0);
                let overlap = pieces(leaf(a));
                let mut sim = parts.intersection(&overlap).count() as f64
                    + 2. * leafparts.intersection(&overlap).count() as f64;
                if origin.len() >= 3 && !stop(&origin) && origin == stem {
                    sim += 8.;
                }
                if origin.len() > 3 && !stop(&origin) && s.to_ascii_lowercase().contains(&origin) {
                    sim += 1.5;
                }
                path = path.max(sim);
                location += common as f64 / (a.split('/').count().max(2) as f64)
                    + if same_dir { 1.0 } else { 0. };
            }
            path += leafparts.intersection(&self.names).count() as f64 * 2.
                + parts.intersection(&self.names).count() as f64 * 0.4;
            row[i] = Evidence {
                lexical: best.sqrt(),
                path,
                location,
                istest,
                ..Default::default()
            };
        }
        let mut keys: Vec<_> = matched.keys().collect();
        keys.sort();
        for k in keys {
            let v = &matched[k];
            let idf = ((files.len() + 1) as f64 / (1 + v.len()) as f64).ln();
            for &(i, f) in v {
                row[i].lexical += self.terms[k] * idf * (f as f64) / (f as f64 + 0.8);
            }
        }
        let mut keys: Vec<_> = refs.keys().collect();
        keys.sort();
        for &key in keys {
            let v = &refs[key];
            let df = v.len();
            if df > files.len() / 2 {
                continue;
            }
            let w = if self.delta.contains(key) { 3. } else { 1. };
            for &i in v {
                row[i].link += w / ((df + 1) as f64).sqrt();
            }
        }
        row
    }
}
