/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! One answer when a planned command needs `mitts` and the build node has none.
//!
//! The gateway starts a command through a wrapper (its exec shim, `env`, a shell), so a missing
//! `mitts` usually shows only as exit status 127 from that wrapper, which a Mitts that started
//! and exited with 127 itself also gives. The two are told apart by looking for `mitts` in the
//! directories of the PATH the command was given, after the start has failed: no process is
//! started and nothing probes for Mitts before a command.

use std::ffi::{OsStr, OsString};
use std::path::Path;

/// What the caller is told when `mitts` is missing on the build node.
pub const MISSING_MITTS: &str = "mitts was not found on the build node: Mitts must be installed \
     on the build node, or `[rust] runner = \"cargo\"` set in the project's prod-code.toml to use Cargo";

/// How the start of a command ended.
#[derive(Clone, Copy, Debug)]
pub enum Start<'a> {
    /// The gateway could not spawn the program.
    SpawnError(&'a std::io::Error),
    /// The process ran and exited with this code (`None` for a signal).
    Exit(Option<i32>),
}

/// [`MISSING_MITTS`] when `argv` runs `mitts` (plainly or behind `env NAME=VALUE ...`), the start
/// ended as a not-found spawn error or exit status 127, and no directory of the PATH the command
/// was given (`path`, or the PATH an `env` argument sets) holds an executable `mitts`.
pub fn missing_mitts<S: AsRef<str>>(
    argv: &[S],
    start: Start<'_>,
    path: Option<&OsStr>,
) -> Option<String> {
    missing_mitts_in(argv, start, path, &is_executable_file)
}

/// [`missing_mitts`] on the filesystem the command saw: `executable` says whether a path is
/// there a regular file (symlinks followed) with an execute permission bit. An overlay shadow
/// hypothesis sees its own files over the workspace, not the gateway's view of it.
pub fn missing_mitts_in<S: AsRef<str>>(
    argv: &[S],
    start: Start<'_>,
    path: Option<&OsStr>,
    executable: &dyn Fn(&Path) -> bool,
) -> Option<String> {
    let path_override = runs_mitts(argv)?;
    let not_found = match start {
        Start::SpawnError(err) => err.kind() == std::io::ErrorKind::NotFound,
        Start::Exit(code) => code == Some(127),
    };
    if !not_found {
        return None;
    }
    let path = path_override.map(OsStr::new).or(path);
    (!path_holds_mitts(path, executable)).then(|| MISSING_MITTS.to_string())
}

/// `Some` when `argv` runs `mitts`: argv[0] is `mitts`, or argv[0] is `env` and the first
/// argument after its `NAME=VALUE` arguments is `mitts`. Inside is the PATH an `env` argument
/// sets, if one does.
fn runs_mitts<S: AsRef<str>>(argv: &[S]) -> Option<Option<&str>> {
    let (first, rest) = argv.split_first()?;
    match first.as_ref() {
        "mitts" => Some(None),
        "env" => {
            let mut path = None;
            for arg in rest {
                let arg = arg.as_ref();
                match arg.split_once('=') {
                    Some((name, value)) if !name.is_empty() => {
                        if name == "PATH" {
                            path = Some(value);
                        }
                    }
                    _ => return (arg == "mitts").then_some(path),
                }
            }
            None
        }
        _ => None,
    }
}

/// Whether an absolute directory of `path` holds `mitts` as a regular file (symlinks followed)
/// with an execute permission bit. Relative and empty entries are skipped.
fn path_holds_mitts(path: Option<&OsStr>, executable: &dyn Fn(&Path) -> bool) -> bool {
    let Some(path) = path else {
        return false;
    };
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .any(|dir| executable(&dir.join("mitts")))
}

/// Whether `path` is, on the gateway's own filesystem, a regular file (symlinks followed) with
/// an execute permission bit.
pub fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The PATH a built `Command` gives its program: the one set on it, else the gateway's own.
pub fn command_path(cmd: &std::process::Command) -> Option<OsString> {
    for (name, value) in cmd.get_envs() {
        if name == "PATH" {
            return value.map(OsStr::to_os_string);
        }
    }
    std::env::var_os("PATH")
}

/// The PATH a shadow hypothesis's command is given: the one in its env, else the gateway's own.
pub fn env_path(env: &[(String, String)]) -> Option<OsString> {
    env.iter()
        .rev()
        .find(|(name, _)| name == "PATH")
        .map(|(_, value)| OsString::from(value))
        .or_else(|| std::env::var_os("PATH"))
}

/// The error text for a spawn failure of exec and RemoteExec: the volume-access diagnostic
/// first, then [`MISSING_MITTS`], else `failed to start <program>: <error>`.
pub fn spawn_error(
    run_dir: &Path,
    argv: &[String],
    path: Option<&OsStr>,
    err: &std::io::Error,
) -> String {
    let program = argv.first().map(String::as_str).unwrap_or_default();
    if super::format_volume_access_diagnostic(run_dir, err).is_none()
        && let Some(message) = missing_mitts(argv, Start::SpawnError(err), path)
    {
        return message;
    }
    super::format_spawn_error(run_dir, program, err)
}

/// After a run that did not time out: sets `error` to [`MISSING_MITTS`] when none is set and
/// the run ended as a missing `mitts`. The exit code is left as it was.
pub fn after_exit(
    argv: &[String],
    exit_code: Option<i32>,
    timed_out: bool,
    error: &mut Option<String>,
    path: Option<&OsStr>,
) {
    after_exit_in(argv, exit_code, timed_out, error, path, &is_executable_file);
}

/// [`after_exit`] on the filesystem the command saw, as [`missing_mitts_in`] takes it.
pub fn after_exit_in(
    argv: &[String],
    exit_code: Option<i32>,
    timed_out: bool,
    error: &mut Option<String>,
    path: Option<&OsStr>,
    executable: &dyn Fn(&Path) -> bool,
) {
    if !timed_out && error.is_none() {
        *error = missing_mitts_in(argv, Start::Exit(exit_code), path, executable);
    }
}

#[cfg(test)]
#[path = "missing_mitts_tests.rs"]
mod tests;
