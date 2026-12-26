/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! How long a remote command may run, and what the caller is told when a limit ended it.

use prod_code_protocol::ExecIdle;

/// The limits of a command. A plain number of seconds is a limit for the whole run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimeLimits {
    /// For the whole run; 0 is the node's default.
    pub total_secs: u64,
    /// Without output, CPU time or I/O of the command; 0 is no such limit.
    pub idle_secs: u64,
}

impl From<u64> for TimeLimits {
    fn from(total_secs: u64) -> Self {
        Self {
            total_secs,
            idle_secs: 0,
        }
    }
}

/// The code that says the idle limit ended a run.
pub const IDLE_TIMEOUT: &str = "idle-timeout";

/// What became of the idle limit of a finished command.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IdleOutcome {
    #[default]
    NotAsked,
    /// The node did not say that it applied the limit: its gateway does not know it.
    Unsupported,
    Applied(ExecIdle),
}

impl IdleOutcome {
    /// `started`: the command ran. One that the node refused had no use for a limit, and the node
    /// says nothing about it.
    pub(super) fn of(limits: TimeLimits, said: Option<ExecIdle>, started: bool) -> Self {
        match said {
            Some(idle) => Self::Applied(idle),
            None if limits.idle_secs > 0 && started => Self::Unsupported,
            None => Self::NotAsked,
        }
    }

    /// The short name of what [`Self::note`] says.
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::Applied(idle) if idle.stopped => Some(IDLE_TIMEOUT),
            Self::Unsupported => Some("idle-timeout-unsupported"),
            _ => None,
        }
    }

    /// Whether the idle limit ended the command, and not the limit of the whole run.
    pub fn stopped(&self) -> bool {
        matches!(self, Self::Applied(idle) if idle.stopped)
    }

    /// What the caller has to know about the limit it set, if anything.
    pub fn note(&self) -> Option<String> {
        match self {
            Self::Applied(idle) if idle.stopped => Some(format!(
                "Stopped by idle_timeout_secs: no progress for {} s, which is no output and next to no CPU time or I/O of the command.",
                idle.limit_secs
            )),
            Self::Unsupported => Some(
                "The node's prod-code is too old for idle_timeout_secs, so only timeout_secs limited the command."
                    .to_string(),
            ),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caller_learns_what_became_of_the_idle_limit() {
        let limits = TimeLimits {
            total_secs: 600,
            idle_secs: 60,
        };
        let said = |stopped| {
            Some(ExecIdle {
                limit_secs: 60,
                stopped,
            })
        };
        let none = IdleOutcome::of(600.into(), None, true);
        assert_eq!((none, none.note()), (IdleOutcome::NotAsked, None));
        let stopped = IdleOutcome::of(limits, said(true), true);
        assert!(stopped.stopped());
        assert!(stopped.note().unwrap().contains("for 60 s"));
        assert_eq!(stopped.code(), Some("idle-timeout"));
        let held = IdleOutcome::of(limits, said(false), true);
        assert!(!held.stopped());
        assert_eq!((held.note(), held.code()), (None, None));
        let old = IdleOutcome::of(limits, None, true);
        assert!(!old.stopped());
        assert!(old.note().unwrap().contains("too old"));
        assert_eq!(old.code(), Some("idle-timeout-unsupported"));
        // A node that is full refuses the command, whatever its version.
        let refused = IdleOutcome::of(limits, None, false);
        assert_eq!(refused, IdleOutcome::NotAsked);
    }
}
