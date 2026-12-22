/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Paths of a change set, confined to the checkout, and the bytes behind them.

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    fmt::Write as _,
    fs::OpenOptions,
    io::Read as _,
    path::{Component, Path, PathBuf},
};

pub(super) const MAX_FILE_BYTES: usize = 1024 * 1024;

pub(super) fn resolve_root(root: &Path) -> Result<PathBuf> {
    let canonical = root
        .canonicalize()
        .with_context(|| format!("cannot resolve workspace root: {}", root.display()))?;
    ensure!(
        canonical.is_dir(),
        "workspace root is not a directory: {}",
        canonical.display()
    );
    Ok(canonical)
}

/// The names of a workspace-relative path. A path into `.git` is refused: a change set edits the
/// working tree and never the repository's own files.
fn segments(raw_path: &str) -> Result<Vec<&str>> {
    ensure!(!raw_path.is_empty(), "edit path must not be empty");
    ensure!(
        !raw_path.ends_with('/') && !raw_path.ends_with('\\'),
        "edit path must name a regular file, not a directory: {raw_path}"
    );
    let requested = Path::new(raw_path);
    ensure!(
        !requested.is_absolute(),
        "edit path must be relative to the workspace: {raw_path}"
    );
    let mut segments = Vec::new();
    for component in requested.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => segments.push(
                part.to_str()
                    .with_context(|| format!("edit path is not valid UTF-8: {raw_path}"))?,
            ),
            Component::ParentDir => {
                bail!("edit path must not contain parent traversal ('..'): {raw_path}");
            }
            Component::RootDir | Component::Prefix(_) => {
                bail!("edit path must be relative to the workspace: {raw_path}");
            }
        }
    }
    ensure!(
        !segments.is_empty(),
        "edit path must name a regular file: {raw_path}"
    );
    ensure!(
        !segments.iter().any(|s| s.eq_ignore_ascii_case(".git")),
        "edit path is inside the repository's .git: {raw_path}"
    );
    Ok(segments)
}

/// An existing regular file: its normalized relative path and its absolute one.
pub(super) fn existing(canonical_root: &Path, raw_path: &str) -> Result<(String, PathBuf)> {
    let segments = segments(raw_path)?;
    let rel = segments.join("/");
    let mut cursor = canonical_root.to_path_buf();
    let mut leaf = None;
    for segment in &segments {
        cursor.push(segment);
        let metadata = std::fs::symlink_metadata(&cursor)
            .with_context(|| format!("path does not exist: {rel}"))?;
        ensure!(
            !metadata.file_type().is_symlink(),
            "symlink component refused in edit path: {rel}"
        );
        leaf = Some(metadata);
    }
    let leaf = leaf.expect("segments is non-empty");
    ensure!(
        leaf.file_type().is_file(),
        "path is not a regular file: {rel}"
    );
    ensure!(
        leaf.len() <= MAX_FILE_BYTES as u64,
        "file exceeds {MAX_FILE_BYTES} byte limit: {rel}"
    );
    let canonical = cursor
        .canonicalize()
        .with_context(|| format!("cannot resolve path: {rel}"))?;
    ensure!(
        canonical.starts_with(canonical_root) && canonical.as_path() != canonical_root,
        "path escapes workspace root: {rel}"
    );
    Ok((rel, canonical))
}

/// A path nothing is at yet: every directory above it that exists is a real directory, and the
/// missing ones are created on apply.
pub(super) fn absent(canonical_root: &Path, raw_path: &str) -> Result<(String, PathBuf)> {
    let segments = segments(raw_path)?;
    let rel = segments.join("/");
    let mut cursor = canonical_root.to_path_buf();
    for (index, segment) in segments.iter().enumerate() {
        cursor.push(segment);
        let metadata = match std::fs::symlink_metadata(&cursor) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                cursor.extend(&segments[index + 1..]);
                return Ok((rel, cursor));
            }
            Err(error) => return Err(error).with_context(|| format!("cannot inspect {rel}")),
        };
        ensure!(
            !metadata.file_type().is_symlink(),
            "symlink component refused in edit path: {rel}"
        );
        ensure!(
            index + 1 == segments.len() || metadata.is_dir(),
            "a file is in the way of the directory above {rel}"
        );
    }
    bail!("path already exists and would be overwritten: {rel}")
}

pub(super) fn read(target: &Path, rel: &str) -> Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(target)
        .with_context(|| format!("cannot open {rel}"))?;
    let metadata = file
        .metadata()
        .with_context(|| format!("cannot stat open file {rel}"))?;
    ensure!(
        metadata.file_type().is_file(),
        "path is not a regular file: {rel}"
    );
    ensure!(
        metadata.len() <= MAX_FILE_BYTES as u64,
        "file exceeds {MAX_FILE_BYTES} byte limit: {rel}"
    );
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take((MAX_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .with_context(|| format!("cannot read {rel}"))?;
    ensure!(
        bytes.len() <= MAX_FILE_BYTES,
        "file exceeds {MAX_FILE_BYTES} byte limit: {rel}"
    );
    Ok(bytes)
}

pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}
