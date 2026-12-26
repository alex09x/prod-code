/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the background pass that embeds declarations takes from the node it runs on.
//!
//! A checkout of 20 000 declarations keeps the model busy for minutes, and the model fills the
//! memory bus and not the cores: with eight threads of 32 the compile of one crate beside it took
//! 47 s and not 18 s, at any priority. Two threads took it to 23 s and still embed at 60% of the
//! speed. A search answers from the words of a declaration meanwhile, so commands come first.

use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

/// A dense vector, shared by every declaration with the same text. The numbers are not in the
/// `Arc` itself: the map below would keep their memory after the last declaration is gone.
pub type Vector = Arc<Vec<f32>>;

/// The vectors in use, by the text they were computed from. A worktree has nearly every
/// declaration of its base checkout, and takes their vectors from here.
#[derive(Default)]
pub(crate) struct Vectors {
    known: HashMap<u128, Weak<Vec<f32>>>,
    /// Entries after the last sweep of vectors no index holds any more.
    swept: usize,
}

impl Vectors {
    pub fn get(&self, passage: &str) -> Option<Vector> {
        self.known.get(&key(passage))?.upgrade()
    }

    pub fn keep(&mut self, passage: &str, vector: &Vector) {
        if self.known.len() > 1000 + 2 * self.swept {
            self.known.retain(|_, vector| vector.strong_count() > 0);
            self.swept = self.known.len();
        }
        self.known.insert(key(passage), Arc::downgrade(vector));
    }
}

fn key(passage: &str) -> u128 {
    xxhash_rust::xxh3::xxh3_128(passage.as_bytes())
}

/// Processor threads of the model that embeds declarations.
pub(crate) const PASSAGE_THREADS: usize = 2;

/// How long a pass rests after a batch that took `batch`, one of `passes` that go on now: long
/// enough that together they take a tenth of the time while the node runs a command. An edit
/// still gets its few vectors at once, because the rest comes after them.
pub(crate) fn rest_after(batch: Duration, command_running: bool, passes: usize) -> Duration {
    if command_running {
        (batch * 9).min(Duration::from_secs(20)) * passes.max(1) as u32
    } else {
        Duration::ZERO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_has_one_vector_while_an_index_holds_it() {
        let mut vectors = Vectors::default();
        let vector: Vector = Arc::new(vec![1.0, 2.0]);
        vectors.keep("Function open", &vector);
        let same = vectors.get("Function open").expect("held");
        assert!(Arc::ptr_eq(&same, &vector));
        assert!(vectors.get("Function close").is_none());
        drop((same, vector));
        assert!(vectors.get("Function open").is_none(), "nobody holds it");

        for n in 0..5000 {
            vectors.keep(&format!("Function f{n}"), &Arc::new(vec![n as f32]));
        }
        assert!(vectors.known.len() <= 1001, "{}", vectors.known.len());
    }

    #[test]
    fn the_pass_takes_a_tenth_of_the_time_while_a_command_runs() {
        let batch = Duration::from_millis(400);
        assert_eq!(rest_after(batch, false, 3), Duration::ZERO);
        assert_eq!(rest_after(batch, true, 1), Duration::from_millis(3600));
        assert_eq!(rest_after(batch, true, 3), Duration::from_millis(10_800));
        let slow = Duration::from_secs(60);
        assert_eq!(rest_after(slow, true, 1), Duration::from_secs(20));
    }
}
