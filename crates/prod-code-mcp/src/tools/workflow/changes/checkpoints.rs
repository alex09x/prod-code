/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Checkpoints: what an applied change set replaced, kept on this machine until [`KEPT`] newer
//! ones exist, or until the checkout is gone and its newest one is a month old. One is saved
//! before the first byte is written, so a write that was cut short can be taken back too.

use super::{Change, Effect, paths};
use crate::cluster::PlacementStore;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const KEPT: usize = 50;

/// The checkpoints of one checkout. Another checkout's are not found here.
pub(in super::super) struct Checkpoints {
    dir: Option<PathBuf>,
    root: PathBuf,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Checkpoint {
    pub id: String,
    pub created_unix: u64,
    pub files: Vec<Saved>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Saved {
    pub path: String,
    pub effect: Effect,
    pub to: Option<String>,
    /// The texts before and after; a file that is not UTF-8 has neither and only moved.
    pub before: Option<String>,
    pub after: Option<String>,
    pub base_sha256: Option<String>,
    /// The permission bits of a file that was there.
    pub mode: Option<u32>,
}

impl Checkpoints {
    /// Beside the user's other state, or nowhere when that is not kept.
    pub fn of(placement: &PlacementStore, root: &Path) -> Result<Self> {
        let root = paths::resolve_root(root)?;
        let mut checkout = paths::sha256_hex(root.to_string_lossy().as_bytes());
        checkout.truncate(16);
        Ok(Self {
            dir: placement
                .directory()
                .map(|dir| dir.join("checkpoints").join(checkout)),
            root,
        })
    }

    /// The id under which `changes` can be rolled back once they are written.
    pub fn save(&self, root: &Path, changes: &[Change]) -> Result<Option<String>> {
        let Some(dir) = &self.dir else {
            return Ok(None);
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let files: Vec<_> = changes
            .iter()
            .map(|change| Saved::of(root, change))
            .collect();
        let mut digest = paths::sha256_hex(&serde_json::to_vec(&files)?);
        digest.truncate(8);
        let checkpoint = Checkpoint {
            id: format!("{:x}-{digest}", now.as_millis()),
            created_unix: now.as_secs(),
            files,
        };
        private_dir(dir)?;
        let of = dir.join(crate::gone_checkouts::CHECKPOINTS_OF);
        if !of.exists() {
            let _ = write_private(&of, &serde_json::to_vec(&self.root)?);
        }
        let temporary = dir.join(format!(".{}.tmp", checkpoint.id));
        write_private(&temporary, &serde_json::to_vec(&checkpoint)?)?;
        std::fs::rename(&temporary, dir.join(format!("{}.json", checkpoint.id)))
            .context("cannot save the checkpoint")?;
        for old in self.ids().iter().skip(KEPT) {
            self.forget(old);
        }
        Ok(Some(checkpoint.id))
    }

    pub fn forget(&self, id: &str) {
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_file(dir.join(format!("{id}.json")));
        }
    }

    pub(super) fn load(&self, id: &str) -> Result<Checkpoint> {
        ensure!(
            !id.is_empty() && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'),
            "not a checkpoint id: {id}"
        );
        let bytes = self
            .dir
            .as_ref()
            .and_then(|dir| std::fs::read(dir.join(format!("{id}.json"))).ok())
            .with_context(|| format!("this checkout has no checkpoint {id}"))?;
        serde_json::from_slice(&bytes).with_context(|| format!("checkpoint {id} is damaged"))
    }

    /// Newest first.
    fn ids(&self) -> Vec<String> {
        let mut ids: Vec<_> = self
            .dir
            .as_ref()
            .and_then(|dir| std::fs::read_dir(dir).ok())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                Some(name.strip_suffix(".json")?.to_string())
            })
            .collect();
        ids.sort_unstable_by(|a, b| b.cmp(a));
        ids
    }

    /// Every path the kept change sets wrote.
    pub fn edited_paths(&self) -> BTreeSet<String> {
        self.ids()
            .iter()
            .filter_map(|id| self.load(id).ok())
            .flat_map(|checkpoint| checkpoint.files)
            .flat_map(|file| std::iter::once(file.path).chain(file.to))
            .collect()
    }

    pub fn list(&self, limit: usize) -> Value {
        let items: Vec<_> = self
            .ids()
            .iter()
            .take(limit)
            .filter_map(|id| self.load(id).ok())
            .map(|checkpoint| {
                let files: Vec<_> = checkpoint
                    .files
                    .iter()
                    .map(|file| json!({"path":file.path,"effect":file.effect,"to":file.to}))
                    .collect();
                json!({"checkpoint":checkpoint.id,"created_unix":checkpoint.created_unix,"files":files})
            })
            .collect();
        json!({"items":items})
    }
}

impl Saved {
    fn of(root: &Path, change: &Change) -> Self {
        Self {
            path: change.path.clone(),
            effect: change.effect,
            to: change.to.clone(),
            before: change.base.as_ref().and(change.before.clone()),
            after: change.after.clone(),
            base_sha256: change.base_sha256(),
            mode: mode_of(&root.join(&change.path)),
        }
    }
}

#[cfg(unix)]
fn mode_of(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt as _;
    Some(std::fs::metadata(path).ok()?.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn mode_of(_: &Path) -> Option<u32> {
    None
}

/// Gives a file that was created anew the permissions it had.
pub(super) fn restore_mode(path: &Path, mode: Option<u32>) {
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

/// Checkpoints hold source text, so only the user reads them.
fn private_dir(dir: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(dir)
        .context("cannot create the checkpoint directory")
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .context("cannot save the checkpoint")
}
