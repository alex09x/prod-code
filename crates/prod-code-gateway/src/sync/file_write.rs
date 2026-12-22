/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::sync::atomic::{AtomicU64, Ordering};

use prod_code_protocol::content_hash;

/// Writes a file a client synced so that a failed write, such as on a full disk, leaves the old
/// content: the text goes to a temporary file next to it, which then replaces it. `fs::write`
/// truncated the file first, and a full disk left it empty (#385).
pub async fn write_synced_file(
    target: &std::path::Path,
    content: &[u8],
    executable: bool,
) -> std::io::Result<()> {
    write_synced_file_impl(None, target, content, executable)
        .await
        .map(|_| ())
}

/// Whether the copy's file has any executable bit, the one property of its mode a sync
/// carries (#1823). Unreadable metadata counts as not executable.
pub(crate) fn is_executable(path: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// Removes the bytecode Python and pytest cached for a module whose source was just replaced.
/// They take a cached file as current when the source has the size and the modification time, in
/// whole seconds, that it records, so of two versions of equal size that arrive within a second
/// the first went on running (#2380).
pub(crate) fn forget_bytecode(source: &std::path::Path) {
    if source.extension().is_none_or(|ext| ext != "py") {
        return;
    }
    let (Some(dir), Some(stem)) = (source.parent(), source.file_stem()) else {
        return;
    };
    let cache = dir.join("__pycache__");
    if !std::fs::symlink_metadata(&cache).is_ok_and(|m| m.is_dir()) {
        return;
    }
    // `cart.cpython-310.pyc`, `cart.cpython-310.opt-1.pyc`, `test_cart.cpython-310-pytest-8.pyc`.
    let module = format!("{}.", stem.to_string_lossy());
    for entry in std::fs::read_dir(&cache).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(&module)
            && name.ends_with(".pyc")
            && let Err(error) = std::fs::remove_file(entry.path())
        {
            tracing::warn!(%error, file = %entry.path().display(), "stale Python bytecode was not removed");
        }
    }
}

/// Returns the hash of the exact successfully committed representation, including config
/// coordination. An error never acknowledges a write to the sync transaction.
pub(crate) async fn write_synced_file_for_workspace(
    workspace_root: &std::path::Path,
    target: &std::path::Path,
    content: &[u8],
    executable: bool,
) -> std::io::Result<u64> {
    write_synced_file_impl(Some(workspace_root), target, content, executable).await
}

async fn write_synced_file_impl(
    workspace_root: Option<&std::path::Path>,
    target: &std::path::Path,
    content: &[u8],
    executable: bool,
) -> std::io::Result<u64> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = target.with_file_name(format!(
        ".{name}.prod-code-sync-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let coordinated_content = if matches!(
        target.file_name().and_then(|name| name.to_str()),
        Some("tsconfig.json" | "jsconfig.json")
    ) {
        crate::ts_cache::seed::coordinate_tsconfig_content(content)
            .unwrap_or_else(|| content.to_vec())
    } else {
        content.to_vec()
    };
    // Hash the exact representation being committed, before rename. A post-write read could
    // observe a command's later edit instead of the bytes this sync successfully delivered.
    let committed_hash = content_hash(&coordinated_content);
    let written = async {
        tokio::fs::write(&temp, &coordinated_content).await?;
        #[cfg(unix)]
        if executable {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755)).await?;
        }
        tokio::fs::rename(&temp, target).await
    }
    .await;
    if let Err(error) = written {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(error);
    }
    forget_bytecode(target);

    if let Some(workspace_root) = workspace_root
        && matches!(
            target.file_name().and_then(|name| name.to_str()),
            Some("tsconfig.json" | "jsconfig.json")
        )
    {
        let metadata_result = if coordinated_content == content {
            crate::sync::config_meta::forget(workspace_root, target).await
        } else {
            crate::sync::config_meta::record(
                workspace_root,
                target,
                content.len() as u64,
                content_hash(content),
                coordinated_content.len() as u64,
                committed_hash,
            )
            .await
        };
        if let Err(error) = metadata_result {
            tracing::warn!(
                error = %error,
                file = %target.display(),
                "sync metadata update failed after config file was committed"
            );
        }
    }
    Ok(committed_hash)
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn write_synced_file_preserves_public_three_argument_api() {
        let temp = tempfile::tempdir().unwrap();
        let root_target = temp.path().join("root.rs");
        crate::write_synced_file(&root_target, b"pub fn root() {}\n", false)
            .await
            .unwrap();
        assert!(root_target.is_file());

        let sync_fs_target = temp.path().join("sync_fs.rs");
        crate::sync_fs::write_synced_file(&sync_fs_target, b"pub fn sync_fs() {}\n", false)
            .await
            .unwrap();
        assert!(sync_fs_target.is_file());
    }

    /// The runs of #2380: a source of equal size and the same second replaces one whose bytecode
    /// is cached. The bytecode of other modules stays.
    #[tokio::test]
    async fn a_replaced_module_loses_its_cached_bytecode() {
        let temp = tempfile::tempdir().unwrap();
        let module = temp.path().join("cart.py");
        let cache = temp.path().join("__pycache__");
        std::fs::create_dir(&cache).unwrap();
        let stale = [
            "cart.cpython-310.pyc",
            "cart.cpython-310.opt-1.pyc",
            "cart.cpython-310-pytest-8.3.4.pyc",
        ];
        let kept = ["cart_items.cpython-310.pyc", "cart.cpython-310.txt"];
        for name in stale.iter().chain(&kept) {
            std::fs::write(cache.join(name), "old").unwrap();
        }
        crate::write_synced_file(&module, b"UNIT = 'USD'\n", false)
            .await
            .unwrap();
        for name in stale {
            assert!(!cache.join(name).exists(), "{name}");
        }
        for name in kept {
            assert!(cache.join(name).exists(), "{name}");
        }
    }

    /// With the interpreter itself, in both directions: a corrected value and a new failure.
    #[tokio::test]
    async fn python_runs_the_text_that_arrived_last() {
        let temp = tempfile::tempdir().unwrap();
        let module = temp.path().join("cart.py");
        let second = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000);
        for unit in ["usd", "USD", "usd"] {
            let text = format!("UNIT = '{unit}'\n");
            crate::write_synced_file(&module, text.as_bytes(), false)
                .await
                .unwrap();
            let file = std::fs::File::options().write(true).open(&module).unwrap();
            file.set_modified(second).unwrap();
            let run = std::process::Command::new("python3")
                .args(["-c", "import cart; print(cart.UNIT)"])
                .current_dir(temp.path())
                .env_remove("PYTHONDONTWRITEBYTECODE")
                .env_remove("PYTHONPYCACHEPREFIX")
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), unit);
            assert!(temp.path().join("__pycache__").is_dir());
        }
    }
}
