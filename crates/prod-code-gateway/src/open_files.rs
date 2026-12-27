/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The limit of open files. A gateway holds three pipes for each language server and more for each
//! command and session. Where its unit does not raise the limit, that is 1024 on most systems, and a
//! busy node could start nothing any more.

/// What a gateway asks for, which is as much as its unit file does.
#[cfg(unix)]
const WANTED: libc::rlim_t = 65_536;

/// The limit to ask for, when the present one is too low and the system lets a process raise it.
#[cfg(unix)]
fn raised(now: libc::rlim_t, most: libc::rlim_t) -> Option<libc::rlim_t> {
    let wanted = WANTED.min(most);
    (wanted > now).then_some(wanted)
}

/// Raises the limit as far as the system lets this process do so. The new one, when it is another.
#[cfg(unix)]
pub fn raise_limit() -> Option<libc::rlim_t> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is a valid `rlimit` for the duration of both calls.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return None;
    }
    limit.rlim_cur = raised(limit.rlim_cur, limit.rlim_max)?;
    let is_set = unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } == 0;
    is_set.then_some(limit.rlim_cur)
}

#[cfg(not(unix))]
pub fn raise_limit() -> Option<u64> {
    None
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_low_limit_is_raised_as_far_as_it_may() {
        for (now, most, wanted) in [
            (1024, 1_048_576, Some(WANTED)),
            (1024, 4096, Some(4096)),
            (WANTED, 1_048_576, None),
            (1_048_576, 1_048_576, None),
            (1024, 1024, None),
        ] {
            assert_eq!(raised(now, most), wanted, "{now} of {most}");
        }
    }
}
