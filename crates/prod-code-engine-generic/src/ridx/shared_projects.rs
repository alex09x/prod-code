/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The Cargo projects that one server opens at the top of a checkout, as they compile the same files.

use anyhow::Result;
use prod_code_protocol::shared_rust::SharedRust;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::config::GenericLspConfig;
use crate::engine::GenericLspEngine;

pub(crate) fn projects_of(config: &GenericLspConfig, root: &Path) -> BTreeSet<PathBuf> {
    match config.is_ridx() {
        true => SharedRust::in_copy(root).projects,
        false => BTreeSet::new(),
    }
}

impl GenericLspEngine {
    /// Whether other projects share files now than when the server was started. It has to open them.
    pub fn has_other_projects(&self) -> bool {
        projects_of(&self.config, &self.workspace_root) != self.projects
    }

    /// `workspaceFolders` for a server that opens these projects.
    pub(crate) fn project_folders(&self) -> Result<Vec<Value>> {
        let folder = |project: &PathBuf| {
            let uri = crate::lsp::workspace_file_uri(&self.workspace_root.join(project))?;
            Ok(json!({ "name": project.to_string_lossy(), "uri": uri }))
        };
        self.projects.iter().map(folder).collect()
    }
}
