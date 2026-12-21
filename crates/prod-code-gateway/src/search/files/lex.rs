// prod-code — Full text and declaration-name retrieval on a worker
// Copyright (c) 2026 Alexander Panasenko
// Contact: alex@prod.codes
// Author: https://prod.codes/about/
// Project: https://github.com/alex09x/prod-code
// SPDX-License-Identifier: MIT OR Apache-2.0
use anyhow::Result;
use std::collections::HashSet;
use tantivy::{
    Index, Searcher, Term,
    collector::TopDocs,
    doc,
    query::{BooleanQuery, BoostQuery, Query, TermQuery},
    schema::{Field, IndexRecordOption, STORED, Schema, TEXT, TantivyDocument, Value},
};

pub struct Lex {
    search: Searcher,
    id: Field,
    path: Field,
    content: Field,
    names: Field,
}
pub fn terms(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|x| x.len() >= 3 && x.len() < 40)
        .map(str::to_ascii_lowercase)
        .filter(|x| seen.insert(x.clone()))
        .take(96)
        .collect()
}
impl Lex {
    pub fn build(files: &[(String, String)], decl: &[String]) -> Result<Self> {
        let mut schema = Schema::builder();
        let id = schema.add_u64_field("id", STORED);
        let path = schema.add_text_field("path", TEXT);
        let content = schema.add_text_field("content", TEXT);
        let names = schema.add_text_field("names", TEXT);
        let idx = Index::create_in_ram(schema.build());
        let mut w = idx.writer_with_num_threads(1, 50_000_000)?;
        for (i, (p, t)) in files.iter().enumerate() {
            w.add_document(
                doc!(id=>i as u64,path=>p.as_str(),content=>t.as_str(),names=>decl[i].as_str()),
            )?;
        }
        w.commit()?;
        w.wait_merging_threads()?;
        let search = idx.reader()?.searcher();
        Ok(Self {
            search,
            id,
            path,
            content,
            names,
        })
    }
    pub fn rank(&self, q: &str, ast: bool) -> Result<Vec<usize>> {
        let mut qs: Vec<Box<dyn Query>> = Vec::new();
        for s in terms(q) {
            for (field, b) in [
                (self.path, 3.0),
                (if ast { self.names } else { self.content }, 1.0),
            ] {
                let term = Term::from_field_text(field, &s);
                qs.push(Box::new(BoostQuery::new(
                    Box::new(TermQuery::new(term, IndexRecordOption::WithFreqs)),
                    b,
                )));
            }
        }
        if qs.is_empty() {
            return Ok(vec![]);
        }
        let hits = self.search.search(
            &BooleanQuery::union(qs),
            &TopDocs::with_limit(100).order_by_score(),
        )?;
        let mut result = Vec::new();
        for (_, addr) in hits {
            let d: TantivyDocument = self.search.doc(addr)?;
            result.push(d.get_first(self.id).unwrap().as_u64().unwrap() as usize);
        }
        Ok(result)
    }
}
