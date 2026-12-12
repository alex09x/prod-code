/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whether a file is an executable as an overlay hypothesis saw it. The missing-`mitts` lookup
//! runs after the hypothesis has exited, in the gateway's mount namespace, where the workspace
//! is the plain copy: a `mitts` the hypothesis deleted is still there, and one it proposed is
//! not. This answers from the hypothesis's files over the workspace instead.

use prod_code_protocol::FileDelta;
use std::path::Path;

use super::hypothesis_view::{HypothesisView, Node};
use super::staging::safe_relative;
use crate::runner::missing_mitts::is_executable_file;

/// Whether the absolute `file` is, in the hypothesis's view of `workspace` with its `files`, a
/// regular file (symlinks followed) with an execute permission bit. A proposed file is one when
/// it is proposed executable, as staging gives it mode 0755 then.
pub(crate) fn executable_in_view(workspace: &Path, files: &[FileDelta], file: &Path) -> bool {
    let view = HypothesisView::new(workspace, files);
    match view.resolve(file, true) {
        Ok((target, Node::Disk)) => is_executable_file(&target),
        Ok((target, Node::Proposed(_))) => proposed_executable(workspace, files, &target),
        _ => false,
    }
}

/// Whether the proposed file at the physical path `target` is proposed executable; the last
/// copy of a path wins, as in staging.
fn proposed_executable(workspace: &Path, files: &[FileDelta], target: &Path) -> bool {
    let root = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
    let Ok(rel) = target.strip_prefix(&root) else {
        return false;
    };
    files
        .iter()
        .rev()
        .find(|f| f.content.is_some() && safe_relative(&f.relative_path).as_deref() == Some(rel))
        .is_some_and(|f| f.is_executable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn delta(path: &str, content: Option<&str>, is_executable: bool) -> FileDelta {
        FileDelta {
            relative_path: path.to_string(),
            content: content.map(|c| c.as_bytes().to_vec()),
            is_executable,
        }
    }

    /// A workspace with an executable `bin/mitts`.
    fn workspace() -> tempfile::TempDir {
        let ws = tempfile::tempdir().unwrap();
        std::fs::create_dir(ws.path().join("bin")).unwrap();
        let mitts = ws.path().join("bin/mitts");
        std::fs::write(&mitts, "#!/bin/sh\nexit 127\n").unwrap();
        std::fs::set_permissions(&mitts, std::fs::Permissions::from_mode(0o755)).unwrap();
        ws
    }

    #[test]
    fn a_mitts_the_hypothesis_deletes_is_not_there() {
        let ws = workspace();
        let mitts = ws.path().join("bin/mitts");
        assert!(executable_in_view(ws.path(), &[], &mitts));
        let files = [delta("bin/mitts", None, false)];
        assert!(!executable_in_view(ws.path(), &files, &mitts));
        // Through a symlinked PATH directory too.
        let link = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(ws.path().join("bin"), link.path().join("bin")).unwrap();
        let through = link.path().join("bin/mitts");
        assert!(executable_in_view(ws.path(), &[], &through));
        assert!(!executable_in_view(ws.path(), &files, &through));
    }

    #[test]
    fn a_proposed_mitts_counts_only_when_proposed_executable() {
        let ws = tempfile::tempdir().unwrap();
        let mitts = ws.path().join("tools/mitts");
        assert!(!executable_in_view(ws.path(), &[], &mitts));
        let plain = [delta("tools/mitts", Some("#!/bin/sh\n"), false)];
        assert!(!executable_in_view(ws.path(), &plain, &mitts));
        let exec = [delta("tools/mitts", Some("#!/bin/sh\n"), true)];
        assert!(executable_in_view(ws.path(), &exec, &mitts));
        // A proposed non-executable copy replaces an executable one on disk.
        let ws = workspace();
        let replaced = [delta("bin/mitts", Some("text\n"), false)];
        assert!(!executable_in_view(
            ws.path(),
            &replaced,
            &ws.path().join("bin/mitts")
        ));
    }

    #[test]
    fn outside_the_workspace_the_gateway_filesystem_answers() {
        let ws = tempfile::tempdir().unwrap();
        let other = workspace();
        let files = [delta("bin/mitts", None, false)];
        assert!(executable_in_view(
            ws.path(),
            &files,
            &other.path().join("bin/mitts")
        ));
    }
}
