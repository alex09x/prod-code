/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whether Rust Intelligence was replaced on disk while a workspace runs it.
//!
//! On Linux a running `ridx` whose file was replaced finds its own path with ` (deleted)` behind it
//! and starts no run of its index any more. It says so to nobody: every answer came from the index
//! of before, as if that was the one of now, until the engine was unloaded. So a workspace whose
//! server has other files on disk is loaded again.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The files of a server as they were when it started. One that is not there yet counts too: without
/// its driver it builds no index, and does not look for it again.
#[derive(Clone, Debug, Default)]
pub(crate) struct ServerFiles(Vec<(PathBuf, Option<Stamp>)>);

/// What tells a file from the one that takes its place.
#[derive(Clone, Debug, PartialEq)]
struct Stamp {
    len: u64,
    written: Option<SystemTime>,
    inode: u64,
}

impl Stamp {
    fn of(path: &Path) -> Option<Self> {
        let file = std::fs::metadata(path).ok().filter(|file| file.is_file())?;
        #[cfg(unix)]
        let inode = std::os::unix::fs::MetadataExt::ino(&file);
        #[cfg(not(unix))]
        let inode = 0;
        Some(Self {
            len: file.len(),
            written: file.modified().ok(),
            inode,
        })
    }
}

impl ServerFiles {
    /// Those of a server that `program` starts, when that is Rust Intelligence. It compiles with the
    /// driver that is beside it. To be taken before the start: a file that is put in place during it
    /// does not run.
    pub(crate) fn of(program: &Path) -> Self {
        if program.file_name().is_none_or(|name| name != "ridx") {
            return Self::default();
        }
        let files = [program.with_file_name("ridx-driver"), program.to_path_buf()];
        let stamped = |path: PathBuf| (path.clone(), Stamp::of(&path));
        Self(files.into_iter().map(stamped).collect())
    }

    /// Whether one of them is another file now. One that is gone tells nothing: an installer can be
    /// about to put the next one there.
    pub(crate) fn are_replaced(&self) -> bool {
        self.0
            .iter()
            .any(|(path, before)| Stamp::of(path).is_some_and(|now| before.as_ref() != Some(&now)))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use crate::lsp::test_support::ridx_server_answering;
    use crate::workspace::SharedWorkspace;
    use prod_code_engine_generic::GenericLspConfig;
    use serde_json::json;
    use std::sync::Arc;

    #[tokio::test]
    async fn a_workspace_whose_server_was_replaced_is_loaded_again() {
        let dir = tempfile::tempdir().unwrap();
        let engine =
            ridx_server_answering(dir.path(), json!({}), GenericLspConfig::default()).await;
        let server = std::path::PathBuf::from(&engine.config.command);
        let workspace = SharedWorkspace::new(
            dir.path().to_path_buf(),
            "rust".to_string(),
            Some(Arc::new(engine)),
            None,
            None,
            None,
        );
        let is_kept = || workspace.reusable_for("rust") && !workspace.has_stale_manifests();
        assert!(is_kept());
        // As an installer does it: the next file is written beside, and takes the name.
        let next = server.with_extension("next");
        std::fs::copy(&server, &next).unwrap();
        assert!(is_kept());
        std::fs::remove_file(&server).unwrap();
        assert!(is_kept(), "there is nothing to start instead");
        std::fs::rename(&next, &server).unwrap();
        assert!(!workspace.reusable_for("rust"));
        assert!(
            workspace.has_stale_manifests(),
            "open sessions go on with the next server"
        );
        // An installer can start a question in between.
        let files = crate::workspace::ServerFiles::of(&server);
        assert!(!files.are_replaced());
        std::fs::write(server.with_file_name("ridx-driver"), "").unwrap();
        assert!(files.are_replaced(), "the driver came after the start");
    }
}
