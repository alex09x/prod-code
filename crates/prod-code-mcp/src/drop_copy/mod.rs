/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The client side of dropping a checkout's copy on the nodes: which copy a target names
//! ([`key`]), the one question to a node and its answer ([`node`]), and the MCP tool
//! `code_drop` ([`tool`]). Nothing here syncs, places or handshakes a checkout, so it works
//! when the local folder is already gone.

pub mod key;
pub mod node;
pub mod tool;

#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod key_tests;
#[cfg(test)]
mod node_tests;
#[cfg(test)]
mod tool_tests;

pub use key::{DropTarget, is_copy_key, key_for_deleted_path, resolve_key};
pub use node::{DropReport, NodeDrop, NodeDropResult, REPLY_TIMEOUT, ask_drop, drop_everywhere};
