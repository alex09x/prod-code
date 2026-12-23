/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! #2390: which errors an edit made, when it also adds code. Every `missing` in a text stands
//! for an error there.

use super::*;

fn errors(text: &str, code: &str) -> Vec<DocDiagnostic> {
    let at = |(line, row): (usize, &str)| {
        let col = row.find("missing")? as u32 + 1;
        let line = line as u32 + 1;
        Some(DocDiagnostic {
            severity: "error".into(),
            code: Some(code.into()),
            message: "Cannot find 'missing'".into(),
            line,
            col,
            source: None,
            note: None,
            end: Some((line, col + 7)),
        })
    };
    text.lines().enumerate().filter_map(at).collect()
}

/// The lines of `after` whose errors are the edit's.
fn new_errors(file: &str, before: &str, after: &str, code: &str) -> Vec<u32> {
    let (old, new) = (errors(before, code), errors(after, code));
    let (mut old_paired, mut new_paired) = (vec![false; old.len()], vec![false; new.len()]);
    pair_same_errors(
        file,
        Side {
            text: before,
            items: &old,
            paired: &mut old_paired,
        },
        Side {
            text: after,
            items: &new,
            paired: &mut new_paired,
        },
    );
    let edit = new.iter().zip(new_paired).filter(|(_, paired)| !paired);
    edit.map(|(d, _)| d.line).collect()
}

/// A function in each language, with a block whose brackets the strings and comments confuse.
const FUNCTIONS: &[(&str, &str, &str)] = &[
    (
        "a.ts",
        "import { open } from \"x\"\n\nexport async function one(\n  a: string,\n): Promise<void> {\n  const s = `}${a ? `{${a}` : \"}\"}{`\n  const r = a.replace(/[{(\\]/]/g, '\\'')\n  // }\n  for (const b of [1, 2]) {\n    missing(b)\n  }\n}\n",
        "export function two() {\n  return 2\n}\n",
    ),
    (
        "a.tsx",
        "export const List = ({ items }) => {\n  return (\n    <ul className=\"a\">\n      Don't {\"}\"}\n      {items.map((i) => (\n        <li key={i}>{missing(i)}</li>\n      ))}\n    </ul>\n  );\n};\n",
        "export const Two = () => <p>It's (two)</p>;\n",
    ),
    (
        "a.go",
        "package a\n\ntype S struct {\n\tb int\n}\n\nfunc (s *S) One(a int) (int, error) {\n\tt := `}\"`\n\tif a > 1 {\n\t\tmissing(t, '{')\n\t}\n\treturn a, nil\n}\n",
        "func (s *S) Two() int {\n\treturn 2\n}\n",
    ),
    (
        "a.cpp",
        "#define OPEN { \\\n  {\nnamespace n\n{\nint one(int a)\n{\n  char c = '}'; /* { */\n  if (a) {\n    missing(c);\n  }\n  return a;\n}\n}\n",
        "int two()\n{\n  return 2;\n}\n",
    ),
    (
        "A.java",
        "class A extends B\n    implements C {\n  @Override\n  public int one(int a) {\n    String s = \"\"\"\n      } \" {\n      \"\"\";\n    return missing(s);\n  }\n}\n",
        "class D {\n  int two() { return 2; }\n}\n",
    ),
    (
        "A.cs",
        "#region Don't\nclass A\n{\n  public async Task<int> One(int a)\n  {\n    var s = $\"{a}}}\";\n    return missing(s);\n  }\n}\n#endregion\n",
        "class D\n{\n  int Two() => 2;\n}\n",
    ),
    (
        "a.kt",
        "class A(val b: Int) {\n  fun one(a: Int): Int {\n    val s = \"${if (a > 1) \"{\" else \"\"}\"\n    return missing(s)\n  }\n}\n",
        "fun two() = 2\n",
    ),
    (
        "a.swift",
        "extension A: B {\n  func one(_ a: Int) -> Int {\n    let s = \"\\(a > 1 ? \"{\" : \"\\(a)\") {\"\n    guard a > 1 else {\n      return missing(s)\n    }\n    return a\n  }\n}\n",
        "func two() -> Int { 2 }\n",
    ),
    (
        "a.py",
        "import os\n\n\nclass A(B):\n    \"\"\"Not code:\n  def x(\n    \"\"\"\n\n    @wrap(1)\n    def one(\n        self,\n        a,\n    ):\n        s = '(' + f\"{a}[\"  # (\n        if a:\n            return call(\n                missing(s),\n            )\n        return s + \\\n            \")\"\n",
        "def two():\n    return 2\n",
    ),
];

#[test]
fn code_added_around_a_function_leaves_its_old_error_old() {
    for (file, one, two) in FUNCTIONS {
        assert_eq!(errors(one, "1").len(), 1, "{file}");
        for after in [format!("{one}\n{two}"), format!("{two}\n{one}")] {
            // A module's imports and package come first, but no reader here minds.
            assert_eq!(new_errors(file, one, &after, "1"), [0u32; 0], "{file}");
        }
    }
}

#[test]
fn the_same_error_in_an_added_function_is_new() {
    for (file, one, _) in FUNCTIONS {
        let lines = one.lines().count() as u32;
        let old = errors(one, "1")[0].line;
        let two = one
            .replace("one", "two")
            .replace("One", "Two")
            .replace("List", "Two");
        assert_ne!(*one, two, "{file}");
        let after = format!("{one}{two}");
        assert_eq!(new_errors(file, one, &after, "1"), [lines + old], "{file}");
        // The function is replaced by another one with the same error.
        assert_eq!(new_errors(file, one, &two, "1"), [old], "{file}");
    }
}

#[test]
fn an_error_stays_old_when_its_own_function_changes() {
    for (file, before, after) in [
        (
            "a.ts",
            "function one() {\n  missing();\n}\n",
            "export async function one(\n  a: string,\n) {\n  first();\n  missing();\n  if (a) {\n    second();\n  }\n}\n",
        ),
        // Without semicolons, a statement ends with its line.
        (
            "a.js",
            "const a = 1\nitems.forEach((i) => {\n  missing(i)\n})\n",
            "const a = 1\nconst b = 2\nitems.forEach((i) => {\n  missing(i)\n})\n",
        ),
        (
            "a.py",
            "class A:\n    def one(self):\n        missing()\n",
            "class A(B):\n    x = [\n        1,\n    ]\n\n    async def one(self, a):\n        first()\n        # why\n        missing()\n",
        ),
        (
            "a.go",
            "func one() {\n\tmissing()\n}\n",
            "func one(a int) error {\n\tfirst()\n\tmissing()\n\treturn nil\n}\n",
        ),
    ] {
        assert_eq!(
            new_errors(file, before, after, "1"),
            [0u32; 0],
            "{file}: {after}"
        );
    }
}

#[test]
fn an_error_is_new_where_the_evidence_ends() {
    let one = "function one() {\n  missing();\n}\n";
    for (why, file, before, after, line) in [
        (
            "another method",
            "a.py",
            "class A:\n    def one(self):\n        missing()\n",
            "class A:\n    def two(self):\n        missing()\n\n    def one(self):\n        pass\n",
            3,
        ),
        (
            "another class",
            "a.py",
            "class A:\n    def one(self):\n        missing()\n",
            "class B:\n    def one(self):\n        missing()\n",
            3,
        ),
        (
            "out of its block",
            "a.py",
            "if a:\n    missing()\n",
            "if a:\n    pass\nmissing()\n",
            3,
        ),
        (
            "a changed line",
            "a.ts",
            one,
            "function one() {\n  call(missing);\n}\n",
            2,
        ),
        (
            "a second copy in the function",
            "a.ts",
            one,
            "function one() {\n  missing();\n  missing();\n}\n",
            3,
        ),
        (
            "brackets that do not match",
            "a.ts",
            one,
            "{\nfunction one() {\n  missing();\n}\n",
            3,
        ),
        (
            "a language without a reader",
            "a.rb",
            "missing\n",
            "missing\na = 1\n",
            1,
        ),
    ] {
        assert_eq!(new_errors(file, before, after, "1"), [line], "{why}");
    }
}

#[test]
fn a_module_that_is_not_installed_is_missing_on_a_changed_import_too() {
    let before = "import { open } from \"missing\";\n";
    let after = "import { open, close } from \"missing\";\n";
    assert_eq!(new_errors("a.ts", before, after, "2307"), [0u32; 0]);
    assert_eq!(new_errors("a.ts", before, after, "2305"), [1]);
    let twice = format!("{after}import other from \"missing\";\n");
    assert_eq!(new_errors("a.ts", before, &twice, "2307"), [2]);
}
