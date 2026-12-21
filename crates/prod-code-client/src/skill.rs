/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::{Context, Result, bail, ensure};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;
use tempfile::NamedTempFile;

const TEXT: &[u8] = include_bytes!("../../../skills/prod-code/SKILL.md");
const PROFILES: &[(&str, &str)] = &[
    ("Codex", ".codex"),
    ("Claude Code", ".claude"),
    ("Gemini CLI", ".gemini"),
    ("Antigravity", ".gemini/config"),
    ("OpenCode", ".config/opencode"),
    ("Pi", ".pi/agent"),
];

#[derive(Clone, Copy, Debug, clap::Subcommand)]
pub enum Action {
    /// Show the local skill state without changing files.
    Status,
    /// Install missing skills and refresh unmodified copies.
    Install,
}

pub fn run(action: Action) -> Result<()> {
    let home = std::env::var_os("HOME").context("HOME is unset")?;
    let home = Path::new(&home);
    ensure!(
        home.is_absolute() && home.is_dir(),
        "HOME must be an absolute directory"
    );
    let mut detected = 0;
    let mut failures = 0;
    for &(name, relative) in PROFILES {
        match profile(home, relative, matches!(action, Action::Install)) {
            Ok(None) => continue,
            Ok(Some(state)) => println!("{name}: {state}"),
            Err(error) => {
                failures += 1;
                eprintln!("{name}: {error:#}");
            }
        }
        detected += 1;
    }
    if detected == 0 {
        println!("No supported agent profiles found.");
    }
    ensure!(
        failures == 0,
        "could not inspect or install {failures} skill(s)"
    );
    Ok(())
}

// Never follow redirects in a provider tree or create a provider profile.
fn directory(path: &Path, create: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => bail!("preserved non-directory or symlink at {}", path.display()),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if create {
                fs::create_dir(path)?;
            }
            Ok(create)
        }
        Err(err) => Err(err.into()),
    }
}

fn profile(home: &Path, relative: &str, install: bool) -> Result<Option<&'static str>> {
    let mut dir = home.to_owned();
    for part in relative.split('/') {
        dir.push(part);
        if !directory(&dir, false)? {
            return Ok(None);
        }
    }
    for part in ["skills", "prod-code-search"] {
        dir.push(part);
        if !directory(&dir, install)? {
            return Ok(Some("missing"));
        }
    }
    let skill = dir.join("SKILL.md");
    let receipt = dir.join(".prod-code-installed");
    let state = match (read(&skill)?, read(&receipt)?) {
        (Some(bytes), _) if bytes == TEXT => return Ok(Some("current")),
        (Some(bytes), Some(previous)) if bytes == previous => "outdated",
        (Some(_), _) => return Ok(Some("preserved custom skill")),
        (None, _) => "missing",
    };
    if !install {
        return Ok(Some(state));
    }
    // Save a byte-for-byte baseline. Only a match permits replacing a previous version.
    publish(&skill, state == "missing")?;
    publish(&receipt, false)?;
    Ok(Some("installed"))
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(Some(fs::read(path)?)),
        Ok(_) => bail!("preserved non-file or symlink at {}", path.display()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn publish(path: &Path, new: bool) -> Result<()> {
    let mut file = NamedTempFile::new_in(path.parent().unwrap())?;
    file.write_all(TEXT)?;
    if new {
        file.persist_noclobber(path)?;
    } else {
        file.persist(path)?;
    }
    Ok(())
}
