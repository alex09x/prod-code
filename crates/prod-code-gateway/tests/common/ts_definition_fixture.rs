/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A generated TypeScript checkout for definition lookups: a chain of library modules
//! re-exported through one barrel, and consumer modules that call the library functions
//! through that barrel. The expected definition of every probe is recorded while generating.

use serde_json::Value;
use std::path::Path;
use std::process::Command;

pub const LIBS: usize = 36;
pub const USERS: usize = 16;

#[derive(Clone)]
pub struct Probe {
    pub file: String,
    pub line: u32,
    pub character: u32,
    pub expect_file: String,
    pub expect_line: u32,
}

fn locate(text: &str, needle: &str) -> (u32, u32) {
    let (line, column) = text
        .lines()
        .enumerate()
        .find_map(|(i, l)| l.find(needle).map(|c| (i, c)))
        .expect("needle in generated text");
    (line as u32, column as u32)
}

/// Writes the checkout under `root`, makes it a git repository, and returns two probes per
/// consumer module: a call site and the declaration it must resolve to.
pub fn generate(root: &Path) -> Vec<Probe> {
    let write = |relative: &str, text: &str| {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "tsconfig.json",
        r#"{"compilerOptions":{"target":"ES2022","module":"ESNext","moduleResolution":"node","strict":true,"noEmit":true},"include":["src/**/*.ts"]}"#,
    );
    let mut declared = Vec::new();
    let mut barrel = String::new();
    for i in 0..LIBS {
        let p = i.wrapping_sub(1);
        let (import, prev, call) = if i > 0 {
            (
                format!("import {{ type Rec{p}, fn{p} }} from \"./lib{p}\";\n"),
                format!("Rec{p} | null"),
                format!("fn{p}(seed)"),
            )
        } else {
            (
                "// root of the chain\n".into(),
                "null".into(),
                "null".into(),
            )
        };
        let text = format!(
            "{import}export interface Rec{i} {{\n  id: number;\n  prev: {prev};\n}}\nexport function fn{i}(seed: number): Rec{i} {{\n  return {{ id: seed + {i}, prev: {call} }};\n}}\n"
        );
        declared.push(locate(&text, &format!("export function fn{i}(")).0);
        write(&format!("src/lib{i}.ts"), &text);
        barrel += &format!("export * from \"./lib{i}\";\n");
    }
    write("src/index.ts", &barrel);
    let mut probes = Vec::new();
    for j in 0..USERS {
        let a = (j * 7 + 3) % LIBS;
        let mut b = (j * 11 + 5) % LIBS;
        if b == a {
            b = (b + 1) % LIBS;
        }
        let text = format!(
            "import {{ fn{a}, fn{b} }} from \"./index\";\nexport const a{j} = fn{a}(1);\nexport const b{j} = fn{b}(2);\n"
        );
        let file = format!("src/use{j}.ts");
        for k in [a, b] {
            let (line, character) = locate(&text, &format!("fn{k}("));
            probes.push(Probe {
                file: file.clone(),
                line,
                character,
                expect_file: format!("src/lib{k}.ts"),
                expect_line: declared[k] as u32,
            });
        }
        write(&file, &text);
    }
    git_init(root);
    probes
}

fn git_init(root: &Path) {
    let identity = [
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "user.name=test",
    ];
    let steps: [&[&str]; 3] = [
        &["init", "-q"],
        &["add", "-A"],
        &["commit", "-qm", "fixture"],
    ];
    for args in steps {
        let mut command = Command::new("git");
        if args[0] == "commit" {
            command.args(identity);
        }
        let out = command.args(args).current_dir(root).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }
}

/// The answer must hold at least one location, and one of them must be the recorded one.
pub fn check(answer: &Value, probe: &Probe) -> Result<(), String> {
    let locations: Vec<&Value> = match answer {
        Value::Array(items) => items.iter().collect(),
        Value::Null => Vec::new(),
        single => vec![single],
    };
    if locations.is_empty() {
        return Err("empty answer".into());
    }
    let hit = locations.iter().any(|loc| {
        let uri = loc
            .get("uri")
            .or_else(|| loc.get("targetUri"))
            .and_then(Value::as_str);
        let line = loc
            .pointer("/range/start/line")
            .or_else(|| loc.pointer("/targetSelectionRange/start/line"))
            .and_then(Value::as_u64);
        uri.is_some_and(|u| u.ends_with(&probe.expect_file))
            && line == Some(u64::from(probe.expect_line))
    });
    if hit {
        Ok(())
    } else {
        Err(format!("wrong location: {answer}"))
    }
}
