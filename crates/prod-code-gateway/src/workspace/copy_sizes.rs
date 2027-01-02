/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Apparent size of each copy, without reading every build tree once a minute: a copy that
//! nobody has used since it was measured has not grown.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::prune::{LAST_USED_MARKER, idle_for};
use super::prune_report::{FileSizes, measure};
use super::usage::in_use_under;

/// A copy in use is measured again after this time.
const REMEASURE: Duration = Duration::from_secs(600);

/// Any copy is measured again after this time: an engine can write to a copy no session is in.
const REMEASURE_IDLE: Duration = Duration::from_secs(6 * 3600);

#[derive(Debug)]
struct Measured {
    files: FileSizes,
    at: SystemTime,
    /// Nobody used the copy while it was measured.
    settled: bool,
}

#[derive(Debug, Default)]
pub struct CopySizes {
    known: HashMap<PathBuf, Measured>,
    loose_files: FileSizes,
}

impl CopySizes {
    /// Measures the directories of `storage_root` that are new or may have changed, and forgets
    /// those that are gone.
    pub fn refresh(&mut self, storage_root: &Path, now: SystemTime) {
        let Ok(entries) = std::fs::read_dir(storage_root) else {
            return;
        };
        let mut before = std::mem::take(&mut self.known);
        self.loose_files = FileSizes::default();
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    let measured = match before.remove(&path) {
                        Some(known) if known.holds(&path, now) => known,
                        _ => Measured::take(&path, now),
                    };
                    self.known.insert(path, measured);
                }
                Ok(kind) if kind.is_file() => {
                    if let Ok(meta) = entry.metadata() {
                        self.loose_files.add(&meta);
                    }
                }
                _ => {}
            }
        }
    }

    pub fn of(&self, path: &Path) -> Option<u64> {
        self.group(std::iter::once(path))
    }

    pub(super) fn group<'a>(&self, paths: impl Iterator<Item = &'a Path>) -> Option<u64> {
        let mut files = paths
            .filter_map(|path| self.known.get(path).map(|m| &m.files))
            .peekable();
        files.peek()?;
        Some(FileSizes::combined(files))
    }

    /// Apparent bytes across cached measurements, including loose files.
    pub fn total(&self) -> u64 {
        FileSizes::combined(
            self.known
                .values()
                .map(|m| &m.files)
                .chain([&self.loose_files]),
        )
    }
}

impl Measured {
    fn take(path: &Path, now: SystemTime) -> Self {
        // Without a record of its last use nothing says later whether it changed.
        let settled = path.join(LAST_USED_MARKER).exists() && !in_use_under(path);
        Self {
            files: measure(path),
            at: now,
            settled,
        }
    }

    fn holds(&self, path: &Path, now: SystemTime) -> bool {
        let age = now.duration_since(self.at).unwrap_or_default();
        let used_since = idle_for(path, now) <= age || in_use_under(path);
        let limit = if self.settled && !used_since {
            REMEASURE_IDLE
        } else {
            REMEASURE
        };
        age < limit
    }
}

#[cfg(test)]
mod tests {
    use super::super::prune::touch_last_used_at;
    use super::*;
    use std::time::UNIX_EPOCH;

    #[test]
    #[cfg(unix)]
    fn hard_links_count_once_in_a_copy_and_across_cached_copies() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let a = root.join("a");
        let b = root.join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let file = a.join("obj");
        std::fs::write(&file, [1; 4096]).unwrap();
        std::fs::hard_link(&file, a.join("other")).unwrap();
        std::fs::hard_link(&file, b.join("obj")).unwrap();
        let mut sizes = CopySizes::default();
        let now = SystemTime::now();
        sizes.refresh(root, now);
        assert_eq!(sizes.of(&a), Some(4096));
        assert_eq!(sizes.of(&b), Some(4096));
        assert_eq!(sizes.total(), 4096);
        std::fs::remove_dir_all(&a).unwrap();
        sizes.refresh(root, now);
        assert_eq!(sizes.total(), 4096);
    }

    #[test]
    fn an_idle_copy_is_measured_once_and_a_used_one_again() {
        let temp = tempfile::tempdir().unwrap();
        let storage = temp.path();
        let copy = storage.join("repo--00000001");
        std::fs::create_dir(&copy).unwrap();
        std::fs::write(copy.join("a"), [0; 1000]).unwrap();
        std::fs::write(storage.join("loose"), [0; 7]).unwrap();
        let start = SystemTime::now();
        let at = |secs: u64| start + Duration::from_secs(secs);
        let used = |secs: u64| {
            let since = at(secs).duration_since(UNIX_EPOCH).unwrap();
            touch_last_used_at(&copy, since.as_secs());
        };
        used(0);
        let marker = std::fs::metadata(copy.join(LAST_USED_MARKER))
            .unwrap()
            .len();
        let mut sizes = CopySizes::default();
        sizes.refresh(storage, at(60));
        assert_eq!(sizes.of(&copy), Some(1000 + marker));
        assert_eq!(sizes.total(), 1007 + marker);

        // Nobody has used it since: it is not read again for hours.
        std::fs::write(copy.join("b"), [0; 500]).unwrap();
        sizes.refresh(storage, at(3600));
        assert_eq!(sizes.of(&copy), Some(1000 + marker));

        // Used after the measurement, which is older than ten minutes.
        used(3000);
        sizes.refresh(storage, at(3660));
        assert_eq!(sizes.of(&copy), Some(1500 + marker));
        std::fs::write(copy.join("c"), [0; 500]).unwrap();
        used(3700);
        sizes.refresh(storage, at(3720));
        assert_eq!(sizes.of(&copy), Some(1500 + marker), "not every minute");
        sizes.refresh(storage, at(4300));
        assert_eq!(sizes.of(&copy), Some(2000 + marker));

        std::fs::remove_dir_all(&copy).unwrap();
        sizes.refresh(storage, at(4400));
        assert_eq!((sizes.of(&copy), sizes.total()), (None, 7));
    }
}
