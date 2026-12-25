/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

#![cfg(test)]

pub(crate) mod fixtures;

mod coverage;
mod dense_eval;
mod graph_eval;
mod java;
mod passes;
mod ranking;
mod scope;
