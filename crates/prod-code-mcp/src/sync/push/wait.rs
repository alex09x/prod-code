/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;
use futures_util::StreamExt;
use tokio::time::Duration;

pub(super) async fn wait_for_message<T>(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    what: &str,
    pick: impl Fn(WireMessage) -> Option<T>,
) -> Result<T> {
    let timeout_secs = if what.contains("probe") { 30 } else { 180 };
    wait_for_message_within(framed, what, Duration::from_secs(timeout_secs), pick).await
}

pub(super) async fn wait_for_message_within<T>(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    what: &str,
    limit: Duration,
    pick: impl Fn(WireMessage) -> Option<T>,
) -> Result<T> {
    wait_for_message_capped(framed, what, limit, MAX_SYNC_WAIT, pick).await
}

/// The longest a sync or probe is waited for while the gateway keeps sending keepalives.
const MAX_SYNC_WAIT: Duration = Duration::from_secs(15 * 60);

/// Waits until `limit` passes with no frame at all, or `cap` in total. A gateway that is still
/// working, seeding a new worktree's copy say, sends keepalives meanwhile (#1164).
pub(super) async fn wait_for_message_capped<T>(
    framed: &mut Framed<AnyStream, ProdCodeCodec>,
    what: &str,
    limit: Duration,
    cap: Duration,
    pick: impl Fn(WireMessage) -> Option<T>,
) -> Result<T> {
    let started = tokio::time::Instant::now();
    let mut deadline = started + limit;
    // Says where it waited and what is known, so a stuck node is not mistaken for a lost
    // upload (#1143).
    let node = gateway_node(framed);
    let timed_out = || {
        anyhow::anyhow!(
            "timed out after {}s waiting for {what} from gateway {node}; files sent \
             before the timeout may already be on that node. Retry the command; if it times \
             out again, check the node with `prod-code status`",
            started.elapsed().as_secs()
        )
    };
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(timed_out());
        }
        match tokio::time::timeout(remaining, framed.next()).await {
            Ok(Some(Ok(WireMessage::LspPayload(_)))) | Ok(Some(Ok(WireMessage::Pong))) => {
                deadline = (tokio::time::Instant::now() + limit).min(started + cap);
            }
            Ok(Some(Ok(WireMessage::Disconnect { reason }))) => {
                anyhow::bail!("gateway disconnected while waiting for {what}: {reason}")
            }
            // Sent while the session was idle, and read by the first sync after that.
            Ok(Some(Ok(WireMessage::Redirect {
                target_addr,
                reason,
            }))) => return Err(crate::session::Moved::error(target_addr, reason)),
            Ok(Some(Ok(msg))) => match pick(msg) {
                Some(value) => return Ok(value),
                None => anyhow::bail!("unexpected message while waiting for {what}"),
            },
            Ok(Some(Err(e))) => anyhow::bail!("frame decode error while waiting for {what}: {e}"),
            Ok(None) => anyhow::bail!("gateway closed connection while waiting for {what}"),
            Err(_) => return Err(timed_out()),
        }
    }
}
