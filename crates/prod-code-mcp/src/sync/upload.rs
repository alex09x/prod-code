/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use prod_code_protocol::FileDelta;

/// Content bytes before base64 framing. Count deletions as entries with no payload.
/// Escape control characters before displaying a repository-supplied filename.
pub(super) fn describe(index: usize, total: usize, files: &[FileDelta]) -> String {
    let mut bytes = 0;
    let mut largest = None;
    let mut peak = 0;
    for file in files {
        let size = file.content.as_ref().map_or(0, Vec::len);
        bytes += size;
        if size > peak {
            largest = Some(&file.relative_path);
            peak = size;
        }
    }
    let count = files.len();
    let mut text = format!("{index}/{total}, {count} file entries, {bytes} content bytes");
    if let Some(path) = largest {
        let name: String = path.escape_debug().take(160).collect();
        text.push_str(&format!(", largest {name} ({peak} bytes)"));
    }
    text
}

#[test]
fn upload_progress_counts_deletions_and_escapes_the_largest_filename() {
    let files = [
        ("gone", None),
        ("x\ny", Some(vec![1; 8])),
        ("z", Some(vec![2])),
    ]
    .map(|(path, content)| FileDelta {
        relative_path: path.into(),
        content,
        is_executable: false,
    });
    assert_eq!(
        describe(2, 3, &files),
        "2/3, 3 file entries, 9 content bytes, largest x\\ny (8 bytes)"
    );
    assert_eq!(describe(1, 1, &[]), "1/1, 0 file entries, 0 content bytes");
}
