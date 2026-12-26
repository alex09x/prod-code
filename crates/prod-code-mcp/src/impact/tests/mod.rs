/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

mod callable_classification;
#[cfg(unix)]
mod ctest_filter;
mod hunks_and_symbols;
mod left_out;
mod mixed_projects;
mod nested_projects;
mod rust_unavailable;
mod selection;
mod signatures_and_filters;
