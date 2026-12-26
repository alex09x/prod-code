/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files that use an item which moves. The rewriting of imports reads the text of a file and
//! knows the common forms, so a file with another form has to be checked against the change.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use crate::parameter_object::Language;
use crate::tools::symbols::find_identifier_on_line;

use super::go_imports::get_go_package;
use super::specifiers::is_symbol_used;

/// The most files that a move checks beside the ones that it writes.
pub(super) const MAX_CHECKED: usize = 24;

/// Whether a file that uses the item goes by the file that it is declared in.
pub(super) fn goes_by_file(lang: Language, file: &Path, target: &Path) -> bool {
    match lang {
        Language::Go => file.parent() != target.parent(),
        Language::Swift | Language::Java => false,
        _ => true,
    }
}

/// The files that use the item which `text`, the source in `file`, calls `name` from `line` on, as
/// far as the analyzer lists them. It can be reading the project yet, and that of TypeScript leaves
/// out the imports.
pub(super) async fn files_using(
    remote: SocketAddr,
    root: &Path,
    file: &Path,
    (text, line, name): (&str, u32, &str),
) -> BTreeSet<PathBuf> {
    let mut rows = text.lines().enumerate();
    let place = rows.find_map(|(row, content)| {
        let at = find_identifier_on_line(content, name).filter(|_| row + 1 >= line as usize)?;
        Some((row, content[..at].encode_utf16().count()))
    });
    let (row, column) = place.unwrap_or_default();
    let params = serde_json::json!({
        "textDocument": { "uri": prod_code_protocol::path::file_uri(file) },
        "position": { "line": row, "character": column },
        "context": { "includeDeclaration": false },
    });
    let method = "textDocument/references";
    let answer = crate::tools::execute_lsp_query(remote, root, file, method, params).await;
    let places = answer.and_then(|answer| crate::signature::parse_locations(&answer));
    let places = places.unwrap_or_default().into_iter();
    places.map(|(path, ..)| path).collect()
}

/// Whether the source `text` has `name` and an import of the module in `file`.
pub(super) fn imports_from(text: &str, name: &str, file: &Path, lang: Language) -> bool {
    let stem = |path: &Path| {
        let stem = path.file_stem().unwrap_or_default();
        stem.to_string_lossy().into_owned()
    };
    let module = match stem(file) {
        _ if lang == Language::Go => get_go_package(file),
        // These stand for their folder.
        its if its == "__init__" || its == "index" => stem(file.parent().unwrap_or(file)),
        its => its,
    };
    let has = |line: &str, word: &str| find_identifier_on_line(line, word).is_some();
    let imports = |line: &str| {
        // An import in Go can be a line of a block.
        let words = ["import", "from", "require", "include"];
        has(line, &module) && (lang == Language::Go || words.iter().any(|word| has(line, word)))
    };
    is_symbol_used(text, name) && text.lines().any(imports)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_with_an_import_of_the_module_can_use_the_item() {
        let py =
            |text: &str, file: &str| imports_from(text, "get", Path::new(file), Language::Python);
        assert!(py("from .a import (\n    get,\n)\n", "/w/shop/a.py"));
        assert!(py("from . import a\na.get()\n", "/w/shop/a.py"));
        assert!(!py("a = {}\na.get(1)\n", "/w/shop/a.py"));
        assert!(!py("from .a import other\n", "/w/shop/a.py"));
        assert!(py("from shop import get\n", "/w/shop/__init__.py"));
        let ts = "export {\n  get,\n} from \"../forms\";\n";
        let index = Path::new("/w/src/forms/index.ts");
        assert!(imports_from(ts, "get", index, Language::TypeScript));
        let cpp = "#include \"a.h\"\nint x = get();\n";
        assert!(imports_from(cpp, "get", Path::new("/w/a.h"), Language::Cpp));
    }

    #[test]
    fn within_a_package_no_file_goes_by_another() {
        let (a, b, c) = (
            Path::new("/w/a/a.go"),
            Path::new("/w/a/b.go"),
            Path::new("/w/c/c.go"),
        );
        assert!(!goes_by_file(Language::Go, a, b) && goes_by_file(Language::Go, a, c));
        assert!(!goes_by_file(Language::Swift, a, c) && goes_by_file(Language::Python, a, b));
    }
}
