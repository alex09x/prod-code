/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The command a RemoteExec request runs. A Rust built-in (check, test, lint, bench) is planned
//! as a Cargo argv and handed to the shared runner rule, resolved from the nearest
//! `prod-code.toml` for the request's working directory; a custom command runs as written.

use std::path::Path;

use anyhow::Result;
use prod_code_protocol::rust_runner::RustRunner;
use prod_code_protocol::{RemoteExecCommand, RemoteExecLanguage, RemoteExecRequest};

/// The argv for `req`, run in `run_dir` inside `workspace`. An invalid `[rust] runner` or an
/// argument Mitts cannot take is an error and no process is started.
pub fn remote_exec_argv(
    req: &RemoteExecRequest,
    run_dir: &Path,
    workspace: &Path,
) -> Result<Vec<String>> {
    let planned = req.to_argv();
    let built_in = req.language == RemoteExecLanguage::Rust
        && !matches!(req.command, RemoteExecCommand::Custom(_));
    if !built_in {
        return Ok(planned);
    }
    RustRunner::load_within(run_dir, workspace)?.argv(planned)
}
