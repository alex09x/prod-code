/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::net::SocketAddr;
use std::path::Path;

use anyhow::{Context, Result};
use url::Url;

use super::directory::cut_block;
use super::markdown::markdown_outline;
use super::options::OutlineOptions;
use super::protobuf::protobuf_outline;
use super::render::render_outline_with;
use crate::tools::execute_lsp_query;

#[cfg(test)]
mod tests;

const OUTLINE_QUERY_BUDGET: std::time::Duration = std::time::Duration::from_secs(60);

/// A file's outline, for the MCP tool and the CLI alike (#362): a Markdown file's headings,
/// read here since no language server serves Markdown; an error for a file no language server
/// serves, rather than the empty answer the checkout's server gives for it; otherwise the file's
/// server's `textDocument/documentSymbol` answer. `hint` says how to list the locals.
pub async fn outline_file(
    remote: SocketAddr,
    workspace_root: &Path,
    file_path: &Path,
    path_str: &str,
    options: &OutlineOptions,
) -> Result<String> {
    // Only a checkout path can be judged missing here: a dependency source can exist on the
    // node alone and still have an outline there (#1141).
    let in_checkout = file_path.is_relative()
        || file_path.starts_with(workspace_root)
        || std::fs::canonicalize(workspace_root).is_ok_and(|root| file_path.starts_with(root));
    if !file_path.exists() && in_checkout {
        anyhow::bail!(crate::remote_fs::missing_file_context(
            workspace_root,
            file_path,
            "cannot outline: file does not exist:",
        ));
    }
    let extension = file_path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if matches!(extension.as_deref(), Some("md" | "markdown")) {
        let text = std::fs::read_to_string(file_path).with_context(|| {
            crate::remote_fs::missing_file_context(workspace_root, file_path, "reading")
        })?;
        let rendered = markdown_outline(&text, path_str, options);
        let (text, _) = cut_block(
            &rendered,
            options.max_bytes.unwrap_or(usize::MAX),
            options.max_items.unwrap_or(usize::MAX),
        );
        return Ok(text);
    }
    if matches!(extension.as_deref(), Some("proto")) {
        let text = std::fs::read_to_string(file_path).with_context(|| {
            crate::remote_fs::missing_file_context(workspace_root, file_path, "reading")
        })?;
        let rendered = protobuf_outline(&text, path_str, options);
        let (text, _) = cut_block(
            &rendered,
            options.max_bytes.unwrap_or(usize::MAX),
            options.max_items.unwrap_or(usize::MAX),
        );
        return Ok(text);
    }
    // No language server serves assembly; its labels and globals are read here (#1935).
    if matches!(extension.as_deref(), Some("s" | "asm")) {
        let text = std::fs::read_to_string(file_path).with_context(|| {
            crate::remote_fs::missing_file_context(workspace_root, file_path, "reading")
        })?;
        let rendered = super::assembly::assembly_outline(&text, path_str, options);
        let (text, _) = cut_block(
            &rendered,
            options.max_bytes.unwrap_or(usize::MAX),
            options.max_items.unwrap_or(usize::MAX),
        );
        return Ok(text);
    }
    // Nor does one have to be installed for a shell script: its functions are read here (#1851).
    if matches!(extension.as_deref(), Some("sh" | "bash" | "zsh")) {
        let text = std::fs::read_to_string(file_path).with_context(|| {
            crate::remote_fs::missing_file_context(workspace_root, file_path, "reading")
        })?;
        let rendered = super::shell::shell_outline(&text, path_str, options);
        let (text, _) = cut_block(
            &rendered,
            options.max_bytes.unwrap_or(usize::MAX),
            options.max_items.unwrap_or(usize::MAX),
        );
        return Ok(text);
    }
    let engine = crate::sync::engine_for_file(file_path);
    if !matches!(
        engine,
        Some("rust" | "go" | "python" | "typescript" | "cpp" | "swift")
    ) {
        let kind = extension.map_or_else(
            || "files without an extension".to_string(),
            |e| format!("`.{e}` files"),
        );
        anyhow::bail!(
            "no outline for {path_str}: language not supported (no language server serves {kind}). \
             prod-code serves Rust, Go, C, C++ and Objective-C, TypeScript and JavaScript, Python \
             and Swift, and outlines Markdown by its headings, Protobuf declarations, assembly \
             labels and shell functions"
        );
    }
    let file_uri = Url::from_file_path(file_path)
        .map_err(|_| anyhow::anyhow!("Invalid file path for URI: {:?}", file_path))?
        .to_string();
    let params = serde_json::json!({
        "textDocument": { "uri": file_uri }
    });
    let source = std::fs::read_to_string(file_path).ok();
    let budget = if matches!(engine, Some("typescript" | "go")) {
        std::time::Duration::from_secs(6)
    } else {
        OUTLINE_QUERY_BUDGET
    };
    let query_fut = outline_query(remote, workspace_root, file_path, params.clone(), budget);
    let (res, note) = if engine == Some("swift") {
        match tokio::time::timeout(std::time::Duration::from_secs(4), query_fut).await {
            Ok(res) => swift_result(source.as_deref(), res)?,
            Err(_) => (
                local_swift_outline_symbols(source.as_deref().unwrap_or("")),
                Some(
                    "outlined locally from Swift source while the remote analyzer is warming or unavailable; this is a lexical outline, not analyzer output. Run `prod-code cluster` to inspect gateway health",
                ),
            ),
        }
    } else if engine == Some("go") {
        let deadline = tokio::time::Instant::now() + budget;
        let first = query_fut.await;
        // A new worktree can finish loading just as gopls gives up on the
        // first document. Retry only that response, within the original limit.
        let result = match first {
            Err(error) if gopls_timeout(&error) && tokio::time::Instant::now() < deadline => {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                outline_query(remote, workspace_root, file_path, params, remaining).await
            }
            result => result,
        };
        let symbols = result.map_err(|error| {
            if gopls_timeout(&error) || error.to_string().starts_with("outline timed out after ") {
                error.context(format!(
                    "Go outline timed out for {path_str}. The worktree may still be syncing or gopls may be loading the package. Check `prod-code cluster`, then retry `prod-code outline {path_str}`."
                ))
            } else {
                error
            }
        })?;
        (symbols, None)
    } else {
        (query_fut.await?, None)
    };
    if engine == Some("typescript") && (res.is_null() || res.as_array().is_some_and(Vec::is_empty))
    {
        anyhow::bail!(
            "no outline symbols found for {path_str}: the language server returned no declarations. \
             Entry points with only imports and top-level statements can have an empty outline. \
             Open the imported module or use `prod-code source {path_str}` to inspect this file."
        );
    }
    let (mut text, _) = render_outline_with(&res, path_str, options, source.as_deref());
    if let Some(note) = note {
        text.push_str(&format!("\n\n(note: {note})"));
    }
    let (text, _) = cut_block(
        &text,
        options.max_bytes.unwrap_or(usize::MAX),
        options.max_items.unwrap_or(usize::MAX),
    );
    Ok(text)
}

/// Immediate connection failures used to escape before the four-second lexical fallback.
/// Preserve protocol/security errors; a local outline is no proof that an analyzer answered.
fn swift_result(
    source: Option<&str>,
    result: Result<serde_json::Value>,
) -> Result<(serde_json::Value, Option<&'static str>)> {
    match result {
        Ok(symbols) => Ok((symbols, None)),
        Err(error) => {
            let message = format!("{error:#}").to_lowercase();
            let transport = error.chain().any(|cause| {
                cause.downcast_ref::<std::io::Error>().is_some_and(|error| {
                    matches!(
                        error.kind(),
                        std::io::ErrorKind::ConnectionRefused
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::ConnectionAborted
                            | std::io::ErrorKind::NotConnected
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::BrokenPipe
                            | std::io::ErrorKind::UnexpectedEof
                    )
                })
            }) || message.contains("host is down")
                || message.contains("no route to host")
                || message.contains("network is unreachable");
            let protected = [
                "tls",
                "certificate",
                "authentication",
                "pinned",
                "pin confirmation",
            ]
            .iter()
            .any(|word| message.contains(word));
            if transport
                && !protected
                && let Some(source) = source
            {
                Ok((
                    local_swift_outline_symbols(source),
                    Some(
                        "outlined locally because the Swift gateway connection failed; this is a lexical outline, not analyzer output. Run `prod-code cluster` to inspect gateway health, then retry",
                    ),
                ))
            } else {
                // The cause goes into the text itself: a caller that shows only the outermost
                // message must still see whether the node was busy, timed out or refused (#1966).
                let cause = format!("{error:#}");
                Err(error).context(format!(
                    "Swift outline unavailable ({cause}); run `prod-code cluster` to inspect gateway health and retry with a reachable Swift node"
                ))
            }
        }
    }
}

fn gopls_timeout(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .to_string()
            .contains("Timeout waiting for gopls response to method 'textDocument/documentSymbol'")
    })
}

async fn outline_query(
    remote: SocketAddr,
    workspace_root: &Path,
    file_path: &Path,
    params: serde_json::Value,
    budget: std::time::Duration,
) -> Result<serde_json::Value> {
    // The pooled session's 180s opening allowance is useful for heavy operations, but an
    // interactive outline must also bound routing, sync, engine load and lock waits (#1178).
    tokio::time::timeout(
        budget,
        execute_lsp_query(
            remote,
            workspace_root,
            file_path,
            "textDocument/documentSymbol",
            params,
        ),
    )
    .await
    .map_err(|_| {
        anyhow::anyhow!(
            "outline timed out after {} ms while waiting for sync, engine load or another query; \
             run `prod-code cluster` to inspect capacity, then retry the outline or select another node",
            budget.as_millis()
        )
    })?
}

pub(crate) fn local_swift_outline_symbols(source: &str) -> serde_json::Value {
    let code_mask =
        crate::tools::references::mask_executable_code(source, std::path::Path::new("file.swift"));
    let masked = crate::tools::references::masked_code_string(source, &code_mask);
    let mut items = Vec::new();
    for (idx, line) in masked.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        for (kw, kind) in [
            ("struct ", 23u64),
            ("class ", 5),
            ("enum ", 10),
            ("protocol ", 11),
            ("actor ", 5),
            ("extension ", 5),
            ("func ", 12),
            ("init(", 9),
        ] {
            if let Some(pos) = trimmed.find(kw)
                && (pos == 0 || trimmed[..pos].ends_with(char::is_whitespace))
            {
                let lead = line.len() - line.trim_start().len();
                let (name, name_start) = if kw == "init(" {
                    ("init".to_string(), lead + pos)
                } else {
                    let rest = &trimmed[pos + kw.len()..];
                    let skipped = rest.len() - rest.trim_start().len();
                    let name: String = rest
                        .trim()
                        .chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '.')
                        .collect();
                    (name, lead + pos + kw.len() + skipped)
                };
                if !name.is_empty() {
                    let line_u32 = idx as u32;
                    // The selection is the declared name only, so a position elsewhere on the
                    // line (a call in a one-line body) is not taken for the declaration (#2083).
                    let utf16 = |bytes: usize| line[..bytes].encode_utf16().count() as u32;
                    let name_from = utf16(name_start);
                    let name_to = utf16(name_start + name.len());
                    items.push(serde_json::json!({
                        "name": name,
                        "kind": kind,
                        "range": {
                            "start": { "line": line_u32, "character": 0 },
                            "end": { "line": line_u32, "character": line.len() as u32 }
                        },
                        "selectionRange": {
                            "start": { "line": line_u32, "character": name_from },
                            "end": { "line": line_u32, "character": name_to }
                        }
                    }));
                }
                break;
            }
        }
    }
    serde_json::Value::Array(items)
}

#[cfg(test)]
mod swift_result_tests {
    use super::swift_result;

    /// The refusal names what went wrong, so a caller showing only the outermost message still
    /// tells a busy node from a refused connection (#1966).
    #[test]
    fn the_unavailable_message_carries_the_underlying_cause() {
        let failure = Err(anyhow::anyhow!("session limit reached on the node"));
        let error = swift_result(Some("struct A {}"), failure).unwrap_err();
        let outermost = error.to_string();
        assert!(
            outermost.contains("Swift outline unavailable")
                && outermost.contains("session limit reached on the node"),
            "{outermost}"
        );
    }
}
