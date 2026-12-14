/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

pub(crate) mod actions;
pub(crate) mod managed;
pub(crate) mod rename_helper;

#[cfg(test)]
mod ridx_idle_tests;
#[cfg(test)]
mod ridx_index_state_tests;
#[cfg(test)]
pub(crate) mod test_support;

pub(crate) use actions::*;
pub(crate) use managed::*;
pub(crate) use rename_helper::*;
