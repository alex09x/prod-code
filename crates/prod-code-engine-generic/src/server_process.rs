/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The process of a language server, with all that it starts.

use std::io;
use std::process::ExitStatus;
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

/// A language server that leads a process group of its own, which ends with it.
///
/// What a package installs as its server can be a script that runs the real one below itself, as
/// `basedpyright-langserver` does. Killing the script alone left the real one running for good, with
/// its memory and its pipes.
pub(crate) struct ServerProcess {
    child: Child,
    /// The number of the group, until that has been killed.
    group: Option<i32>,
}

impl ServerProcess {
    pub(crate) fn spawn(command: &mut Command) -> io::Result<Self> {
        command.kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let child = command.spawn()?;
        let group = child.id().and_then(|pid| i32::try_from(pid).ok());
        Ok(Self { child, group })
    }

    pub(crate) fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.child.stdin.take()
    }

    pub(crate) fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    pub(crate) fn take_stderr(&mut self) -> Option<ChildStderr> {
        self.child.stderr.take()
    }

    /// Kills the server and what it has started.
    pub(crate) fn start_kill(&mut self) -> io::Result<()> {
        self.kill_group();
        self.child.start_kill()
    }

    /// The status of the server when it has ended. What it has started ends then too.
    pub(crate) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait()?;
        if status.is_some() {
            self.kill_group();
        }
        Ok(status)
    }

    /// Kills the group once. The system can give its number to others when nobody is left in it.
    fn kill_group(&mut self) {
        let Some(group) = self.group.take().filter(|group| *group > 1) else {
            return;
        };
        #[cfg(unix)]
        {
            unsafe extern "C" {
                fn kill(pid: i32, sig: i32) -> i32;
            }
            // SAFETY: a plain system call. The group was made for this server when it started.
            let _ = unsafe { kill(-group, 9) };
        }
        #[cfg(not(unix))]
        let _ = group;
    }
}

impl Drop for ServerProcess {
    fn drop(&mut self) {
        self.kill_group();
    }
}
