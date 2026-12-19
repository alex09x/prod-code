/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::admission::{is_disk_refusal, no_alternative_note};

/// The text a gateway refuses a run with for 4% free, as `disk_outcome` writes it (#2290).
const REFUSAL: &str = "refused: node linux-7 has only 4% free on /srv/prod-code/ws";

#[test]
fn a_gateway_disk_refusal_is_recognised_in_both_its_forms() {
    assert!(is_disk_refusal(REFUSAL));
    assert!(is_disk_refusal(
        "refused: node linux-7 has only 42.2 GB free on /srv/ws (95% full)"
    ));
    assert!(!is_disk_refusal(
        "refused: path must belong to this checkout's copy"
    ));
    assert!(!is_disk_refusal("node linux-7 has only 4% free on /srv/ws"));
}

/// A strict pin that refuses for disk fails once, and says the pinned node, its free share and
/// that the pin forbids moving to another node (#2290).
#[test]
fn a_strict_pin_refused_for_disk_names_the_node_and_forbids_moving() {
    let remote: std::net::SocketAddr = "127.0.0.1:20007".parse().unwrap();
    let text = format!("{REFUSAL}{}", no_alternative_note(remote, true));
    assert!(
        text.starts_with("refused: node linux-7 has only 4% free"),
        "{text}"
    );
    assert!(
        text.contains("the pin to 127.0.0.1:20007 forbids moving to another node"),
        "{text}"
    );
    assert!(!text.contains("No other eligible node"), "{text}");
}

/// Without a pin, the refusal still says no other node was eligible.
#[test]
fn an_unpinned_refusal_says_no_other_node_was_eligible() {
    let remote: std::net::SocketAddr = "127.0.0.1:20007".parse().unwrap();
    let text = format!("{REFUSAL}{}", no_alternative_note(remote, false));
    assert!(
        text.contains("No other eligible node was available"),
        "{text}"
    );
    assert!(!text.contains("forbids moving"), "{text}");
}
