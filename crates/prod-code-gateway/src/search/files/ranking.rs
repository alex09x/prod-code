/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::{Snapshot, fast, lex, rerank};
use crate::search::scoring::rank_with;
use anyhow::Result;
use prod_code_protocol::SearchHit;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

const DEPTH: usize = 100;

fn parts(s: &str) -> HashSet<String> {
    let mut clean = String::new();
    let mut lower = false;
    for c in s.chars() {
        if lower && c.is_ascii_uppercase() {
            clean.push(' ')
        }
        clean.push(c.to_ascii_lowercase());
        lower = c.is_ascii_lowercase();
    }
    clean
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|x| x.len() >= 2)
        .map(String::from)
        .collect()
}

struct Channel<'a> {
    paths: &'a [usize],
    reason: &'static str,
}
fn location(text: &str, terms: &[String]) -> (u32, String) {
    let mut best = 0;
    let mut row = (1, "");
    for (i, line) in text.lines().enumerate() {
        let lower = line.to_ascii_lowercase();
        let score = terms
            .iter()
            .filter(|s| lower.contains(*s))
            .map(String::len)
            .sum::<usize>();
        if score > best || (best == 0 && row.1.is_empty()) {
            row = ((i + 1) as u32, line.trim());
            best = score;
        }
    }
    (
        row.0,
        row.1
            .chars()
            .filter(|c| !c.is_control())
            .take(240)
            .collect(),
    )
}

impl Snapshot {
    fn path_matches(&self, focus: &str, anchors: &[&str]) -> Vec<usize> {
        let keys = parts(focus);
        let names = parts(&anchors.join(" "));
        let mut freq = HashMap::new();
        let tokens: Vec<_> = self.terms.files.iter().map(|p| parts(p)).collect();
        for word in tokens.iter().flatten() {
            *freq.entry(word).or_insert(0usize) += 1;
        }
        let mut scores = vec![0.; tokens.len()];
        for (i, ws) in tokens.iter().enumerate() {
            if anchors.contains(&self.terms.files[i].as_str()) {
                continue;
            }
            for w in ws {
                let weight = usize::from(keys.contains(w)) + 2 * usize::from(names.contains(w));
                scores[i] +=
                    weight as f64 * ((tokens.len() + 1) as f64 / (freq[w] + 1) as f64).ln();
            }
            scores[i] = (scores[i] * 100.).round();
        }
        fast::ordered(&scores, DEPTH)
    }

    fn references(&self, anchors: &[&str], text: &[usize]) -> Vec<usize> {
        let mut seeds: Vec<_> = anchors
            .iter()
            .filter_map(|p| self.terms.ids.get(*p).copied())
            .collect();
        if seeds.is_empty() {
            seeds.extend(text.iter().take(3).copied())
        }
        let mut links = vec![0.; self.docs.len()];
        for i in seeds.into_iter().take(5) {
            for &(j, w) in &self.edges[i] {
                links[j] += w;
            }
        }
        fast::ordered(&links, DEPTH)
    }

    pub(super) fn rank(&self, query: &str, q: &Value, limit: usize) -> Result<Vec<SearchHit>> {
        let n = self.docs.len();
        if n == 0 {
            return Ok(Vec::new());
        }
        let mut seen = HashSet::new();
        let declarations: Vec<_> = rank_with(&self.declarations, query, None, DEPTH, None)
            .into_iter()
            .filter_map(|hit| self.terms.ids.get(&hit.file).copied())
            .filter(|id| seen.insert(*id))
            .collect();
        let focus = [
            "pr_title",
            "review_comment",
            "intent",
            "failure_excerpt",
            "implementation_files",
            "given_file",
            "anchor_file",
            "changed_file",
        ]
        .iter()
        .filter_map(|&s| q.get(s))
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join(" ");
        let mut anchors: Vec<_> = ["anchor_file", "given_file", "changed_file"]
            .iter()
            .filter_map(|&s| q[s].as_str())
            .collect();
        if let Some(a) = q["implementation_files"].as_array() {
            anchors.extend(a.iter().filter_map(Value::as_str))
        }
        let text = self.text.rank(query, false)?;
        let focused = self.text.rank(&focus, false)?;
        let symbols = self.text.rank(query, true)?;
        let paths = self.path_matches(&focus, &anchors);
        let edges = self.references(&anchors, &text);
        // Rank within each family first. Otherwise an extra query over the same
        // text field would get an extra vote against an exact identifier match.
        let mut structure = fast::fuse(
            n,
            &[
                (&declarations, 1.),
                (&text, 1.),
                (&focused, 1.),
                (&symbols, 0.5),
                (&paths, 1.4),
                (&edges, 0.65),
            ],
            35.,
        );
        self.terms.prioritize(&mut structure, q);
        let (words, related, locations) = self.terms.score(&self.docs, q);
        let mut rank = fast::fuse(
            n,
            &[
                (&structure, 1.),
                (&words, 0.65),
                (&related, 0.30),
                (&locations, 0.40),
            ],
            30.,
        );
        self.terms.prioritize(&mut rank, q);
        let mut names = rank
            .iter()
            .map(|&i| self.terms.files[i].clone())
            .collect::<Vec<_>>();
        let changed = rerank::rerank(q, &self.docs, &mut names);
        let channels = [
            Channel {
                paths: &declarations,
                reason: "declaration",
            },
            Channel {
                paths: &symbols,
                reason: "name or path",
            },
            Channel {
                paths: &text,
                reason: "full text or path",
            },
            Channel {
                paths: &focused,
                reason: "query context",
            },
            Channel {
                paths: &words,
                reason: "identifier terms",
            },
            Channel {
                paths: &edges,
                reason: "identifier link",
            },
            Channel {
                paths: &related,
                reason: "shared identifiers",
            },
            Channel {
                paths: &paths,
                reason: "path",
            },
            Channel {
                paths: &locations,
                reason: "file name",
            },
        ];
        let terms = lex::terms(if focus.is_empty() { query } else { &focus });
        Ok(names
            .into_iter()
            .take(limit)
            .enumerate()
            .map(|(j, file)| {
                let i = self.terms.ids[&file];
                let mut reasons: Vec<String> = channels
                    .iter()
                    .filter_map(|ch| {
                        ch.paths
                            .iter()
                            .position(|&v| i == v)
                            .map(|pos| format!("{} #{}", ch.reason, pos + 1))
                    })
                    .collect();
                if changed && rank[j] != i {
                    reasons.push("context rerank".into());
                }
                let (line, signature) = location(&self.docs[&file], &terms);
                SearchHit {
                    file,
                    line,
                    signature,
                    kind: "file".into(),
                    name: String::new(),
                    container: None,
                    doc: String::new(),
                    score: None,
                    rank_reasons: Some(reasons),
                }
            })
            .collect())
    }
}
