/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

mod admission_eval;
mod cargo_manifest_eval;
mod coalescing_eval;
mod fixtures;
mod generic_eval;
mod nested_engines_eval;
mod pruning_bytes_eval;
mod pruning_eval;
mod pruning_main_space_eval;
mod pruning_pin_eval;
mod pruning_users_eval;
#[cfg(unix)]
mod shared_projects;
mod slow_loader_eval;
mod worktree_eval;
mod worktree_lifecycle_eval;
