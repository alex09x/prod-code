/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Files with scripts in them: components of Vue, Svelte and Astro, and pages.

use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;

use super::files::folder;
use crate::move_item::ownership::normalize;

const MARKUP: [&str; 6] = ["vue", "svelte", "astro", "html", "htm", "mdx"];

fn ending(file: &Path) -> &str {
    let extension = file.extension().and_then(|it| it.to_str());
    extension.unwrap_or_default()
}

pub(super) fn is_markup(file: &Path) -> bool {
    MARKUP.contains(&ending(file))
}

/// `text` of `file` as a parser of scripts can read it. Of a file with markup the scripts are left,
/// at the places where they are.
pub(super) fn code_of<'t>(text: &'t str, file: &Path) -> Cow<'t, str> {
    if !is_markup(file) {
        return Cow::Borrowed(text);
    }
    let mut code = String::with_capacity(text.len());
    let mut at = 0;
    for script in scripts_in(text, ending(file)) {
        if script.start < at {
            continue;
        }
        code.push_str(&blank(&text[at..script.start]));
        code.push_str(&text[script.clone()]);
        at = script.end;
    }
    code.push_str(&blank(&text[at..]));
    Cow::Owned(code)
}

/// Blanks that are as long as `text`, with its line breaks.
fn blank(text: &str) -> String {
    let same = |byte: u8| {
        if matches!(byte, b'\n' | b'\r') {
            byte as char
        } else {
            ' '
        }
    };
    text.bytes().map(same).collect()
}

/// The places of the scripts in a file.
fn scripts_in(text: &str, ending: &str) -> Vec<Range<usize>> {
    match ending {
        // What is between the first two lines `---`.
        "astro" => {
            let mut lines = text.match_indices("---").map(|(at, _)| at);
            let start = lines.next().filter(|at| text[..*at].trim().is_empty());
            let end = start.and_then(|_| lines.next());
            let front = start.zip(end).map(|(start, end)| start + 3..end);
            let tags = tags(text).into_iter().map(|it| it.code);
            front.into_iter().chain(tags).collect()
        }
        // The imports are paragraphs of their own.
        "mdx" => {
            let mut found: Vec<Range<usize>> = Vec::new();
            let (mut at, mut is_code, mut is_fence) = (0, false, false);
            for line in text.split_inclusive('\n') {
                // An example in the text is none of it.
                is_fence ^= line.trim_start().starts_with("```");
                let is_first = line.starts_with("import ") || line.starts_with("export ");
                is_code = !is_fence && (is_first || (is_code && !line.trim().is_empty()));
                if is_code {
                    found.push(at..at + line.len());
                }
                at += line.len();
            }
            found
        }
        // The other scripts of a page have no imports, and some of them are data.
        _ => {
            let is_page = ending.starts_with("htm");
            let tags = tags(text)
                .into_iter()
                .filter(|it| match word_of(it.words, "type") {
                    Some(kind) => kind == "module",
                    None => !is_page,
                });
            tags.map(|it| it.code).collect()
        }
    }
}

struct Tag<'t> {
    /// What stands behind the name of the tag.
    words: &'t str,
    code: Range<usize>,
}

/// The `<script>` tags of a text. What looks like one in a script is a text there.
fn tags(text: &str) -> Vec<Tag<'_>> {
    const OPEN: &str = "<script";
    let (mut found, mut at) = (Vec::new(), 0);
    while let Some(next) = text[at..].find(OPEN) {
        let words = at + next + OPEN.len();
        let rest = &text[words..];
        let is_tag = rest.starts_with(|c: char| c.is_whitespace() || c == '>');
        let Some(end) = rest.find('>').filter(|_| is_tag) else {
            at = words;
            continue;
        };
        let start = words + end + 1;
        at = text[start..]
            .find("</script")
            .map_or(text.len(), |it| start + it);
        found.push(Tag {
            words: &rest[..end],
            code: start..at,
        });
    }
    found
}

fn word_of<'t>(words: &'t str, name: &str) -> Option<&'t str> {
    let behind = words.split_once(&format!("{name}="))?.1;
    let quote = behind
        .chars()
        .next()
        .filter(|it| matches!(it, '"' | '\''))?;
    behind[1..].split(quote).next()
}

/// Whether the page `text` in `page` loads `file`, and whether as a plain script.
pub(super) fn loads(text: &str, page: &Path, file: &Path) -> Option<bool> {
    let mut tags = tags(text).into_iter();
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    tags.find_map(|tag| {
        let source = word_of(tag.words, "src")?;
        let source = source.split(['?', '#']).next().unwrap_or(source);
        let is_it = match source.strip_prefix('/') {
            // It goes by the root of the server, which can be any folder.
            Some(path) => file.ends_with(path) && path.ends_with(&*name),
            None => normalize(&folder(page).join(source)) == file,
        };
        is_it.then(|| word_of(tag.words, "type") != Some("module"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scripts_of_a_file_stay_at_their_places() {
        for (file, text, code) in [
            (
                "a.vue",
                "<template>é</template>\n<script setup lang=\"ts\">\nimport x from \"./x\";\n</script>\n<style></style>\n",
                "import x from \"./x\";",
            ),
            (
                "a.svelte",
                "<script>\n  let a;\n</script>\n<scripts>no</scripts>\n",
                "let a;",
            ),
            (
                "a.astro",
                "---\nimport x from \"./x\";\n---\n<p>a</p>\n",
                "import x from \"./x\";",
            ),
            (
                "a.mdx",
                "import x from \"./x\";\n\n# Title\n\nimport is a word\n",
                "import x from \"./x\";",
            ),
            ("a.html", "<p>let a;</p>", ""),
            (
                "a.html",
                "<script>let a;</script><script type=\"module\">let b = `<script>c<\\/script>`;</script>\n",
                "let b = `<script>c<\\/script>`;",
            ),
            (
                "a.mdx",
                "```js\nimport y from \"./y\";\n```\n\nimport x from \"./x\";\n",
                "import x from \"./x\";",
            ),
            (
                "a.astro",
                "---\nconst a = `<script>${b}</script>`;\n---\n",
                "const a = `<script>${b}</script>`;",
            ),
            ("a.js", "let a;", "let a;"),
        ] {
            let found = code_of(text, Path::new(file));
            assert_eq!(found.len(), text.len(), "{file}");
            assert_eq!(found.lines().count(), text.lines().count(), "{file}");
            let first = found.trim().lines().next().unwrap_or_default();
            assert_eq!(first, code, "{file}");
            assert_eq!(found.find(code), text.find(code), "{file}");
        }
    }

    #[test]
    fn a_page_tells_how_it_loads_a_script() {
        let page =
            "<script src=\"js/a.js\"></script><script type='module' src='/js/b.js?v=1'></script>";
        let loads = |file: &str| loads(page, Path::new("/w/public/i.html"), Path::new(file));
        assert_eq!(loads("/w/public/js/a.js"), Some(true));
        assert_eq!(loads("/w/public/js/b.js"), Some(false));
        assert_eq!(loads("/w/public/a.js"), None);
        assert_eq!(loads("/w/other/js/a.js"), None);
    }
}
