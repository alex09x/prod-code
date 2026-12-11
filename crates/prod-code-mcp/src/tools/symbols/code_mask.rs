/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Rust source text with comments and string literals blanked out, so a text scan for `pub use`
//! does not take `// pub use inner::Kind;` or a quoted example for a real export.

/// `text` with every comment and string literal replaced by spaces (newlines kept), so byte
/// offsets and line structure stay the same.
pub(super) fn mask_comments_and_strings(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    while i < b.len() {
        let end = if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
            line_end(b, i)
        } else if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            block_end(b, i)
        } else if b[i] == b'"' {
            quoted_end(b, i + 1)
        } else if b[i] == b'r' && is_raw_start(b, i) {
            raw_end(b, i)
        } else {
            i += 1;
            continue;
        };
        for byte in &mut out[i..end] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
        i = end;
    }
    // Only ASCII bytes were overwritten and multi-byte sequences lie wholly inside a blanked
    // range, so each blanked range turned into ASCII spaces entirely.
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

fn line_end(b: &[u8], from: usize) -> usize {
    b[from..]
        .iter()
        .position(|&c| c == b'\n')
        .map_or(b.len(), |n| from + n)
}

fn block_end(b: &[u8], from: usize) -> usize {
    let (mut depth, mut i) = (0usize, from);
    while i < b.len() {
        if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            depth += 1;
            i += 2;
        } else if b[i] == b'*' && b.get(i + 1) == Some(&b'/') {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    b.len()
}

fn quoted_end(b: &[u8], mut i: usize) -> usize {
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    b.len()
}

fn is_raw_start(b: &[u8], at: usize) -> bool {
    if at > 0 && (b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_') {
        return false;
    }
    let hashes = b[at + 1..].iter().take_while(|&&c| c == b'#').count();
    b.get(at + 1 + hashes) == Some(&b'"')
}

fn raw_end(b: &[u8], at: usize) -> usize {
    let hashes = b[at + 1..].iter().take_while(|&&c| c == b'#').count();
    let mut closing = vec![b'#'; hashes + 1];
    closing[0] = b'"';
    let body = at + 2 + hashes;
    b[body..]
        .windows(closing.len())
        .position(|w| w == closing.as_slice())
        .map_or(b.len(), |n| body + n + closing.len())
}

#[cfg(test)]
mod tests {
    use super::mask_comments_and_strings as mask;

    #[test]
    fn blanks_comments_and_strings_and_keeps_code() {
        let text = "// pub use a::K;\n/* pub use /* b::K; */ c::K; */\npub use d::K; \"pub use e::K;\"\nr#\"pub use f::K;\"#";
        let masked = mask(text);
        assert_eq!(masked.len(), text.len());
        assert_eq!(masked.matches("pub use").count(), 1);
        assert!(masked.contains("pub use d::K;"));
        assert_eq!(masked.lines().count(), text.lines().count());
    }
}
