/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

mod call;
pub(crate) mod detach;
pub mod dispatch;
pub mod failover;
pub mod failover_pin;
mod frames;
pub mod rebalance;
#[cfg(test)]
mod rebalance_pin_tests;
mod rebalance_task;
mod reload;
mod stdin;
#[cfg(unix)]
mod stdin_unix;
pub mod transport;

#[cfg(test)]
mod disk_refusal_tests;
#[cfg(test)]
mod dispatch_tests;
#[cfg(test)]
mod issue_1814_tests;
#[cfg(test)]
mod reload_budget_tests;
#[cfg(test)]
mod reload_pending_tests;
#[cfg(all(test, unix))]
mod reload_process_tests;
#[cfg(all(test, unix))]
mod reload_shared_stdio_tests;
#[cfg(test)]
mod reload_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transport_loop_tests;
#[cfg(test)]
mod transport_serve_tests;
#[cfg(test)]
mod transport_tests;

pub use dispatch::{
    MAX_TOOL_CALL_TIMEOUT, MCP_TOOL_CALL_TIMEOUT, handle_mcp_request, resolve_tool_call_timeout,
};
pub use failover::{is_retryable_connection_error, rediscover_node};
pub use failover_pin::{is_unstarted_connection_error, retry_permitted};
pub use transport::{run_stdio_mcp_server, serve_mcp_requests};
