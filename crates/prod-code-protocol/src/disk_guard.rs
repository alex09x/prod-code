/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The node's disk guard: its limits, the text of its refusal, and what a caller is told to do.
//! The gateway builds the refusal here and the clients recognise it here, so they cannot drift.

/// A node refuses a command when less than this many GB is free on the workspace disk.
pub const MIN_FREE_GB: f64 = 5.0;
/// A node refuses a command when more than this percent of the workspace disk is used.
pub const MAX_USED_PERCENT: f64 = 95.0;

const REFUSAL_START: &str = "refused: node ";
const FREE_MARKER: &str = " GB free on ";
const GUIDANCE_MARKER: &str = "Nothing was run. Free workspace disk space on that node and retry";

/// Whether the disk is too full to start a command.
pub fn is_over_limits(free_gb: f64, used_pct: f64) -> bool {
    free_gb < MIN_FREE_GB || used_pct > MAX_USED_PERCENT
}

/// The text a node answers with when its disk is too full; it starts with `refused: node`.
pub fn refusal_message(hostname: &str, free_gb: f64, path: &str, used_pct: f64) -> String {
    format!(
        "{REFUSAL_START}{hostname} has only {free_gb:.1}{FREE_MARKER}{path} ({used_pct:.0}% full)"
    )
}

/// What to do after the refusal, with the limits it applies.
pub fn refusal_guidance() -> String {
    format!(
        "{GUIDANCE_MARKER}: it refuses a command when less than {MIN_FREE_GB:.0} GB is free \
         or more than {MAX_USED_PERCENT:.0}% of the disk is used."
    )
}

/// Whether `text` holds the disk guard's refusal.
pub fn is_refusal(text: &str) -> bool {
    text.match_indices(REFUSAL_START)
        .any(|(at, _)| has_refusal_shape(&text[at + REFUSAL_START.len()..]))
}

/// `rest` starts after `refused: node ` and must read
/// `<host> has only <N> GB free on <path> (<P>% full)`, with the tail ending the line.
fn has_refusal_shape(rest: &str) -> bool {
    let line = rest.lines().next().unwrap_or("");
    let Some((host, after)) = line.split_once(" has only ") else {
        return false;
    };
    let Some((free, tail)) = after.split_once(FREE_MARKER) else {
        return false;
    };
    let Some((path, pct)) = tail.rsplit_once(" (") else {
        return false;
    };
    let Some(pct) = pct.strip_suffix("% full)") else {
        return false;
    };
    !host.is_empty()
        && !host.contains(' ')
        && !path.is_empty()
        && free.parse::<f64>().is_ok()
        && pct.parse::<f64>().is_ok()
}

/// `text` with the guidance appended when it holds the disk refusal; any other text, and a text
/// that already carries the guidance, is returned unchanged.
pub fn with_guidance(text: &str) -> String {
    if !is_refusal(text) || text.contains(GUIDANCE_MARKER) {
        return text.to_string();
    }
    format!("{}\n{}", text.trim_end(), refusal_guidance())
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFUSAL: &str =
        "refused: node build-node has only 42.3 GB free on /srv/workspaces/demo (95% full)";

    #[test]
    fn the_refusal_keeps_its_start_and_names_space_path_and_percent() {
        let text = refusal_message("build-node", 3.2, "/srv/workspaces/demo", 97.0);
        assert!(text.starts_with("refused: node build-node"), "{text}");
        assert!(
            text.contains("3.2 GB free on /srv/workspaces/demo (97% full)"),
            "{text}"
        );
        assert!(is_refusal(&text));
    }

    #[test]
    fn limits_refuse_past_each_edge_only() {
        assert!(is_over_limits(4.9, 50.0));
        assert!(is_over_limits(50.0, 95.1));
        assert!(!is_over_limits(5.0, 95.0));
        assert!(!is_over_limits(42.3, 50.0));
    }

    #[test]
    fn guidance_follows_the_refusal_text_once() {
        let once = with_guidance(REFUSAL);
        assert!(once.starts_with(REFUSAL), "{once}");
        assert!(
            once.contains("Free workspace disk space on that node and retry"),
            "{once}"
        );
        assert!(
            once.contains("less than 5 GB is free or more than 95%"),
            "{once}"
        );
        assert_eq!(with_guidance(&once), once);
        let wrapped = with_guidance(&format!("remote test failed to start: {REFUSAL}"));
        assert!(
            wrapped.starts_with("remote test failed to start: refused: node"),
            "{wrapped}"
        );
    }

    #[test]
    fn other_errors_pass_through_unchanged() {
        for other in [
            "cannot start sample",
            "refused: node build-node is draining",
            "refused: node build-node is draining; 10 GB free on /srv/workspaces/demo",
            "refused: node build-node has only lots GB free on /srv (95% full)",
            "node has only 3 GB free",
        ] {
            assert_eq!(with_guidance(other), other);
        }
    }
}
