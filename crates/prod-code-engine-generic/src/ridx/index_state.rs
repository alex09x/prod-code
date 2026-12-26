/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The index state of a loaded ridx engine, for `code_status`: building, built, idle (not
//! built, no build running) or failed with its error, read from one `ridx/status` answer.

use prod_code_protocol::{IndexPhase, WorkspaceIndex};
use serde_json::Value;
use std::time::Duration;

use crate::engine::GenericLspEngine;

use super::declares_status;

/// How long `code_status` waits for one engine's `ridx/status`: a stuck engine reads `unknown`
/// instead of holding the status back.
pub const STATUS_WAIT: Duration = Duration::from_millis(1500);

/// The state of the workspace `name` from a `ridx/status` result. The worst root decides:
/// failed, then building, then idle, then built. A result without roots is `unknown`.
pub fn classify(name: &str, status: &Value) -> WorkspaceIndex {
    let Some(roots) = status
        .get("roots")
        .and_then(Value::as_array)
        .filter(|roots| !roots.is_empty())
    else {
        return WorkspaceIndex::new(name, IndexPhase::Unknown);
    };
    let flag = |root: &Value, key: &str| root.get(key).and_then(Value::as_bool) == Some(true);
    let mut phase = IndexPhase::Built;
    for root in roots {
        // Changes stay pending after a run that failed, and nothing is going until the next one.
        let building = flag(root, "building");
        let error = root
            .get("error")
            .and_then(Value::as_str)
            .filter(|e| !e.is_empty());
        if let (false, Some(error)) = (building, error) {
            return WorkspaceIndex::failed(name, error);
        }
        let this = if building || flag(root, "pendingChanges") {
            IndexPhase::Building
        } else if !flag(root, "indexed") {
            IndexPhase::Idle
        } else {
            IndexPhase::Built
        };
        // Building outranks idle, idle outranks built.
        phase = match (phase, this) {
            (IndexPhase::Building, _) | (_, IndexPhase::Building) => IndexPhase::Building,
            (IndexPhase::Idle, _) | (_, IndexPhase::Idle) => IndexPhase::Idle,
            _ => IndexPhase::Built,
        };
    }
    WorkspaceIndex::new(name, phase)
}

impl GenericLspEngine {
    /// The index state of this engine's workspace `name`. `unknown` for a server that is not
    /// Rust Intelligence or declares no `ridx/status`, and when it does not answer within
    /// [`STATUS_WAIT`].
    pub async fn ridx_index_state(&self, name: &str) -> WorkspaceIndex {
        let unknown = || WorkspaceIndex::new(name, IndexPhase::Unknown);
        if !self.config.is_ridx() || !self.caps_satisfy(declares_status).await {
            return unknown();
        }
        match tokio::time::timeout(STATUS_WAIT, self.ridx_status(STATUS_WAIT)).await {
            Ok(Ok(status)) => classify(name, &status),
            _ => unknown(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn phase(status: Value) -> IndexPhase {
        classify("wt", &status).phase
    }

    /// An idle-unbuilt root is not building and not built; an indexed one is built; a failed
    /// one carries its error without a path.
    #[test]
    fn idle_built_and_failed_roots_read_differently() {
        let idle = json!({"roots": [{"root": "/w/wt", "indexed": false, "building": false}]});
        assert_eq!(phase(idle), IndexPhase::Idle);
        let built = json!({"roots": [{"root": "/w/wt", "indexed": true, "building": false}]});
        assert_eq!(phase(built), IndexPhase::Built);
        let failed = json!({"roots": [{"root": "/w/wt", "indexed": false, "building": false,
            "error": "cannot read /w/wt/Cargo.toml"}]});
        let state = classify("wt", &failed);
        assert_eq!(state.phase, IndexPhase::Failed);
        assert_eq!(state.error.as_deref(), Some("cannot read Cargo.toml"));
        // A run failed, and the changes that it did not bring in are still there.
        let stuck = json!({"roots": [{"root": "/w/wt", "indexed": true, "building": false,
            "pendingChanges": true, "error": "no matching package"}]});
        assert_eq!(phase(stuck), IndexPhase::Failed);
    }

    #[test]
    fn a_running_or_queued_build_is_building_and_no_roots_is_unknown() {
        let building = json!({"roots": [{"indexed": false, "building": true, "error": "old"}]});
        assert_eq!(phase(building), IndexPhase::Building);
        let pending = json!({"roots": [{"indexed": true, "pendingChanges": true}]});
        assert_eq!(phase(pending), IndexPhase::Building);
        assert_eq!(phase(json!({"roots": []})), IndexPhase::Unknown);
        assert_eq!(phase(json!({})), IndexPhase::Unknown);
        let mixed = json!({"roots": [{"indexed": true}, {"indexed": false}]});
        assert_eq!(phase(mixed), IndexPhase::Idle);
    }
}
