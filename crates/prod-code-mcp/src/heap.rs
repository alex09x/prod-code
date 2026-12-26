/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Keeps the state of async work off the stack, where a test and a Tokio thread have 2 MiB.

use std::future::Future;
use std::pin::Pin;

/// The work that `make` gives, on the heap. `Box::pin(work())` makes it on the stack of its caller
/// first, and a debug build has a place for each of these in the frame of the caller for as long
/// as that runs. With 10 KiB for a tool the frame that chooses one of them had 557 KiB.
#[inline(never)]
pub(crate) fn on_heap<F: Future>(make: impl FnOnce() -> F) -> Pin<Box<F>> {
    Box::pin(make())
}
