/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::collections::HashMap;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::shared::SharedWorkspace;

/// A server that one session has for itself.
pub(crate) struct PrivateServer {
    pub server: Arc<prod_code_engine_generic::GenericLspEngine>,
    /// What is held for it until it has settled.
    pub _settling: crate::admission::Settling,
}

pub struct SessionView {
    pub session_id: u64,
    pub worktree_root: PathBuf,
    /// The workspace the session's queries run against: the loaded one, or the validation view
    /// derived from it.
    pub workspace: Arc<SharedWorkspace>,
    /// The loaded workspace the session is counted against, for idle eviction.
    pub accounted: Arc<SharedWorkspace>,
    pub is_single_owner: Arc<AtomicBool>,
    pub(crate) private_ridx: tokio::sync::OnceCell<PrivateServer>,
    /// Learns of the files that this session's client changes.
    pub(crate) search: Option<crate::search::SearchIndexes>,
    pub(crate) validation_guard: Option<tokio::sync::OwnedMutexGuard<()>>,
    pub(crate) lease: Option<WorkspaceLease>,
    pub(crate) owner: Option<WorktreeOwner>,
}

impl SessionView {
    pub fn is_single_owner(&self) -> bool {
        self.is_single_owner.load(Ordering::SeqCst)
    }

    pub(crate) fn start_retirement(&mut self) -> Option<tokio::task::JoinHandle<()>> {
        let mut lease = self.lease.take()?;
        let owner = self.owner.take();
        let validation_guard = self.validation_guard.take();
        let workspace = Arc::clone(&self.workspace);
        let session_id = self.session_id;
        Some(tokio::spawn(async move {
            clear_session_overlays(&workspace, session_id).await;
            drop(validation_guard);
            drop(owner);
            let base_lease = lease._base_lease.take();
            if let Some(ws) = lease.workspace.take() {
                ws.touch();
                let remaining = ws.active_sessions.fetch_sub(1, Ordering::SeqCst) - 1;
                if remaining == 0 && ws.unloaded.load(Ordering::SeqCst) {
                    ws.detach_overlay().await;
                }
            }
            drop(base_lease);
            drop(lease);
        }))
    }

    pub(crate) async fn retire(mut self) {
        if let Some(retirement) = self.start_retirement()
            && let Err(err) = retirement.await
        {
            tracing::warn!(%err, session_id = self.session_id, "session retirement task failed");
        }
    }
}

impl Drop for SessionView {
    fn drop(&mut self) {
        let _ = self.start_retirement();
    }
}

/// One counted attachment to a loaded workspace. Until it is transferred into a
/// [`SessionView`], dropping the handshake future returns the count automatically.
pub struct WorkspaceLease {
    pub(crate) workspace: Option<Arc<SharedWorkspace>>,
    pub(crate) _base_lease: Option<Box<WorkspaceLease>>,
}

impl WorkspaceLease {
    pub(crate) fn acquire(workspace: Arc<SharedWorkspace>) -> Self {
        workspace.active_sessions.fetch_add(1, Ordering::Relaxed);
        let base_lease = workspace
            .base_workspace
            .as_ref()
            .map(|base| Box::new(WorkspaceLease::acquire(Arc::clone(base))));
        Self {
            workspace: Some(workspace),
            _base_lease: base_lease,
        }
    }

    pub fn workspace(&self) -> &Arc<SharedWorkspace> {
        self.workspace.as_ref().expect("a live workspace lease")
    }
}

impl Deref for WorkspaceLease {
    type Target = SharedWorkspace;
    fn deref(&self) -> &Self::Target {
        self.workspace()
    }
}

impl Drop for WorkspaceLease {
    fn drop(&mut self) {
        let base_lease = self._base_lease.take();
        if let Some(workspace) = self.workspace.take() {
            workspace.touch();
            let remaining = workspace.active_sessions.fetch_sub(1, Ordering::SeqCst) - 1;
            if remaining == 0
                && workspace.base_workspace.is_some()
                && workspace.unloaded.load(Ordering::SeqCst)
            {
                let ws = Arc::clone(&workspace);
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        ws.detach_overlay().await;
                        drop(base_lease);
                    });
                    return;
                } else {
                    let _ = std::thread::spawn(move || {
                        if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        {
                            rt.block_on(async move {
                                ws.detach_overlay().await;
                                drop(base_lease);
                            });
                        }
                    });
                    return;
                }
            }
        }
        drop(base_lease);
    }
}

#[derive(Clone)]
pub struct DirectEditLeaseHandle {
    pub session_id: u64,
    pub is_active: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct WorktreeEntry {
    pub count: usize,
    pub direct_edit_lease: Option<DirectEditLeaseHandle>,
}

pub(crate) type WorktreeOwners = Arc<std::sync::Mutex<HashMap<PathBuf, WorktreeEntry>>>;

pub struct WorktreeOwner {
    pub(crate) root: PathBuf,
    pub(crate) session_id: u64,
    pub(crate) owners: WorktreeOwners,
}

impl Drop for WorktreeOwner {
    fn drop(&mut self) {
        let mut owners = self.owners.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = owners.get_mut(&self.root) {
            entry.count = entry.count.saturating_sub(1);
            if let Some(lease) = &entry.direct_edit_lease
                && lease.session_id == self.session_id
            {
                entry.direct_edit_lease = None;
            }
            if entry.count == 0 {
                owners.remove(&self.root);
            }
        }
    }
}

pub(crate) async fn clear_session_overlays(workspace: &SharedWorkspace, session_id: u64) {
    if let Some(engine) = &workspace.generic_engine
        && let Err(err) = engine.close_session(session_id).await
    {
        tracing::warn!(error = %err, session_id, "failed to drop generic session overlays");
    }
}
