/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! The folder of a new file, on the node that checks a move.

use std::net::SocketAddr;
use std::path::Path;

use super::specifiers::display;
use crate::parameter_object::Language;

/// A folder that is there only for the check. The TypeScript server finds no file in a folder that
/// does not exist, although it has the text of the file.
pub(super) struct NewFolder<'r> {
    remote: SocketAddr,
    root: &'r Path,
    path: String,
}

const TIMEOUT_SECS: u64 = 20;

impl<'r> NewFolder<'r> {
    pub async fn make(remote: SocketAddr, root: &'r Path, file: &Path) -> Option<Self> {
        let is_script = matches!(
            Language::of(file),
            Some(Language::TypeScript | Language::JavaScript)
        );
        let folder = file.parent().filter(|it| is_script && !it.exists())?;
        let folder = Self {
            remote,
            root,
            path: display(root, folder),
        };
        // Without it the check says that nothing leads to the file.
        folder.run(&["mkdir", "-p"]).await.ok()?;
        Some(folder)
    }

    pub async fn remove(self) {
        // One with files in it stays.
        let _ = self.run(&["rmdir", "-p"]).await;
    }

    async fn run(&self, command: &[&str]) -> anyhow::Result<()> {
        let mut command: Vec<String> = command.iter().map(|it| it.to_string()).collect();
        command.push(self.path.clone());
        crate::exec::run_remote(
            self.remote,
            self.root,
            None,
            command,
            Vec::new(),
            TIMEOUT_SECS,
            false,
            |_, _| {},
        )
        .await?;
        Ok(())
    }
}
