/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use clap::Subcommand;
use std::path::PathBuf;

/// Navigation and analysis commands.
#[derive(Subcommand, Debug)]
pub enum QueryCommands {
    /// Jump to symbol definition: prod-code def <file> <line> <col>, or --symbol NAME
    Def {
        #[arg(required_unless_present = "symbol")]
        file: Option<PathBuf>,
        #[arg(required_unless_present = "symbol")]
        line: Option<u32>,
        #[arg(required_unless_present = "symbol")]
        col: Option<u32>,
        /// The symbol by name (`Type::method`, `module::function`) instead of a position (repeatable for batch queries; #330, #1123).
        #[arg(long, conflicts_with_all = ["line", "col"])]
        symbol: Vec<String>,
        /// Also print the definition's code, numbered, with its doc comments (enabled by default; #306, #1121).
        #[arg(long, default_value_t = false)]
        body: bool,
        /// Print only the definition's file:line:col location without its body (#1121).
        #[arg(long, visible_alias = "location-only", default_value_t = false)]
        no_body: bool,
    },
    /// Inspect symbol type & docs: prod-code hover <file> <line> <col>, or --symbol NAME
    Hover {
        #[arg(required_unless_present = "symbol")]
        file: Option<PathBuf>,
        #[arg(required_unless_present = "symbol")]
        line: Option<u32>,
        #[arg(required_unless_present = "symbol")]
        col: Option<u32>,
        /// The symbol by name (`Type::method`, `module::function`) instead of a position (repeatable for batch queries; #330, #1123).
        #[arg(long, conflicts_with_all = ["line", "col"])]
        symbol: Vec<String>,
    },
    /// Find all references to symbol: prod-code refs <file> <line> <col>, or --symbol NAME
    Refs {
        #[arg(required_unless_present = "symbol")]
        file: Option<PathBuf>,
        #[arg(required_unless_present = "symbol")]
        line: Option<u32>,
        #[arg(required_unless_present = "symbol")]
        col: Option<u32>,
        /// The symbol by name (`Type::method`, `module::function`) instead of a position (repeatable for batch queries; #330, #1123).
        #[arg(long, conflicts_with_all = ["line", "col"])]
        symbol: Vec<String>,
        /// Number of context lines before and after each reference to print (#1122).
        #[arg(short = 'C', long, default_value_t = 0)]
        context: usize,
        /// Another checkout to search as well, the name resolved there too (repeatable; with
        /// --symbol) (#375).
        #[arg(long = "in", value_name = "DIR")]
        also_in: Vec<PathBuf>,
        /// Explicitly build the package index (e.g. for SwiftPM) if needed to find cross-file references.
        #[arg(long, default_value_t = false)]
        build_index: bool,
    },
    /// Who calls the function at a position: prod-code callers <file> <line> <col>, or --symbol NAME
    Callers {
        #[arg(required_unless_present = "symbol")]
        file: Option<PathBuf>,
        #[arg(required_unless_present = "symbol")]
        line: Option<u32>,
        #[arg(required_unless_present = "symbol")]
        col: Option<u32>,
        /// The symbol by name (`Type::method`, `module::function`) instead of a position (repeatable for batch queries; #330, #1123).
        #[arg(long, conflicts_with_all = ["line", "col"])]
        symbol: Vec<String>,
        /// Levels to walk: 1 is the direct ones; more gives a tree (at most 6).
        #[arg(long, default_value_t = 1)]
        depth: usize,
        /// Explicitly build the package index (e.g. for SwiftPM) if needed to find cross-file callers.
        #[arg(long, default_value_t = false)]
        build_index: bool,
    },
    /// What the function at a position calls: prod-code callees <file> <line> <col>, or --symbol NAME
    Callees {
        #[arg(required_unless_present = "symbol")]
        file: Option<PathBuf>,
        #[arg(required_unless_present = "symbol")]
        line: Option<u32>,
        #[arg(required_unless_present = "symbol")]
        col: Option<u32>,
        /// The symbol by name (`Type::method`, `module::function`) instead of a position (repeatable for batch queries; #330, #1123).
        #[arg(long, conflicts_with_all = ["line", "col"])]
        symbol: Vec<String>,
        /// Levels to walk: 1 is the direct ones; more gives a tree (at most 6).
        #[arg(long, default_value_t = 1)]
        depth: usize,
    },
    /// Implementations of the trait / interface at a position: prod-code impls <file> <line> <col>, or --symbol NAME
    Impls {
        #[arg(required_unless_present = "symbol")]
        file: Option<PathBuf>,
        #[arg(required_unless_present = "symbol")]
        line: Option<u32>,
        #[arg(required_unless_present = "symbol")]
        col: Option<u32>,
        /// The symbol by name (`Type::method`, `module::function`) instead of a position (repeatable for batch queries; #330, #1123).
        #[arg(long, conflicts_with_all = ["line", "col"])]
        symbol: Vec<String>,
    },
    /// What the type at a position implements, or what the trait requires: prod-code supertypes
    /// <file> <line> <col>, or --symbol NAME
    Supertypes {
        #[arg(required_unless_present = "symbol")]
        file: Option<PathBuf>,
        #[arg(required_unless_present = "symbol")]
        line: Option<u32>,
        #[arg(required_unless_present = "symbol")]
        col: Option<u32>,
        /// The symbol by name (`Type`, `module::Trait`) instead of a position (repeatable for batch queries; #330, #1123).
        #[arg(long, conflicts_with_all = ["line", "col"])]
        symbol: Vec<String>,
        /// Levels to walk: 1 is the direct ones; more gives a tree (at most 6).
        #[arg(long, default_value_t = 1)]
        depth: usize,
    },
    /// Declarations named like a query across the workspace: prod-code symbols <name>. Given an
    /// existing file instead, its outline (the same as `prod-code outline <file>`).
    Symbols { target: String },
    /// The declarations of a file or directory, nested: prod-code outline <path>
    Outline {
        file: PathBuf,
        /// Also list the local variables inside functions and methods.
        #[arg(long, default_value_t = false)]
        locals: bool,
        /// Only these kinds, comma-separated: function, method, struct, class, field, ...
        #[arg(long, value_delimiter = ',')]
        kinds: Vec<String>,
        /// Only what the language exports (Go capitals, Rust `pub`, Swift `public`, TS `export`).
        #[arg(long, default_value_t = false)]
        exported: bool,
        /// Most bytes listed (a directory's default is 40000; 0 = no budget).
        #[arg(long)]
        max_bytes: Option<usize>,
        /// Most symbols listed.
        #[arg(long)]
        max_items: Option<usize>,
    },
    /// Blast radius of the uncommitted changes: changed functions, their callers and the affected tests
    Impact {
        /// Git ref to diff against (default: working tree vs HEAD)
        #[arg(long)]
        base: Option<String>,
        /// Caller levels to follow
        #[arg(long, default_value_t = 4)]
        depth: usize,
        /// Seconds the whole analysis may take (1 to 600). A language server of another
        /// language than the project's, such as Swift in a Rust repository, can need longer
        /// than the default to read a project cold.
        #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u64).range(1..=600))]
        budget_secs: u64,
        /// Run the affected tests afterwards
        #[arg(long)]
        run: bool,
        /// For CI: run the affected tests, or the whole suite when the selection cannot be
        /// trusted; write a Markdown summary to `$GITHUB_STEP_SUMMARY` when it is set; exit
        /// with the tests' status
        #[arg(long, conflicts_with = "run")]
        ci: bool,
        #[arg(long)]
        json: bool,
    },
    /// Run the tests and explain every failure: site, code, callers, what changed
    ///
    /// Includes printed Rust assert_eq/assert_ne operands and supported Node assert values.
    /// Rust retains left/right order; no expected/actual role is inferred. Truncated or
    /// unsupported output remains raw text, and no expression is evaluated.
    Diagnose {
        /// Test filter (as for `prod-code test`)
        filter: Option<String>,
        #[arg(long, default_value_t = 0)]
        timeout_secs: u64,
        #[arg(long)]
        json: bool,
    },
    /// Analyzer diagnostics for a file, in memory (no build): prod-code diagnostics <file>
    Diagnostics {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Unreferenced functions, methods and types across the checkout
    DeadCode {
        /// Also list exported / public symbols nothing in the checkout uses
        #[arg(long)]
        include_exported: bool,
        /// Whole-program graph reachability analysis from entry points (main, public APIs, tests, route handlers)
        #[arg(long)]
        reachability: bool,
        /// Stop after this many source files
        #[arg(long, default_value_t = 400)]
        max_files: usize,
        #[arg(long)]
        json: bool,
    },
    /// Remove every orphan the dead-code scan finds, in one type-checked edit: prod-code prune [--apply] [--patch] [--commit]
    Prune {
        /// Stop after this many source files
        #[arg(long, default_value_t = 400)]
        max_files: usize,
        /// Whole-program graph reachability analysis to detect and prune circular unreachable dead code
        #[arg(long)]
        reachability: bool,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
        /// Output a formatted Git commit patch (compatible with git apply / git am)
        #[arg(long)]
        patch: bool,
        /// Create a Git commit after applying the pruned changes
        #[arg(long)]
        commit: bool,
        #[arg(long)]
        json: bool,
    },
    /// Show a source file that lives on the gateway (std, registry, SDK): prod-code source <path> [--line N] [--context K]
    Source {
        path: String,
        #[arg(long)]
        line: Option<u32>,
        #[arg(long, default_value_t = 20)]
        context: u32,
    },
    /// Find code by what it does. Pass --files to rank workspace files.
    Search {
        /// What the code does, in words.
        query: String,
        /// Rank unique files using text, paths and symbols on the selected worker.
        #[arg(long)]
        files: bool,
        /// Hits to return.
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// Restrict search to this relative file or directory.
        #[arg(long)]
        path: Option<String>,
    },
    /// Literal or regex text search across the workspace with enclosing symbol context.
    Grep {
        /// Regular expression or literal string to search for.
        pattern: String,
        /// Optional file or directory path to restrict the search scope.
        #[arg(value_name = "PATH")]
        target_path: Option<String>,
        /// Restrict search to this file or directory (flag alias for positional PATH).
        #[arg(long)]
        path: Option<String>,
        /// Treat pattern as a literal string (-F / --fixed-strings) instead of a regex.
        #[arg(short = 'F', long)]
        fixed_strings: bool,
        /// Case-insensitive search (-i / --ignore-case); default is smart-case.
        #[arg(short = 'i', long)]
        ignore_case: bool,
        /// Include file globs (repeatable, e.g. --include '*.rs').
        #[arg(long = "include", alias = "glob")]
        include: Vec<String>,
        /// Exclude file globs (repeatable, e.g. --exclude '*_test.go').
        #[arg(long = "exclude")]
        exclude: Vec<String>,
        /// Maximum matches to return (default 50, max 500).
        #[arg(short = 'm', long, default_value_t = 50)]
        max_results: usize,
        /// Number of context lines before and after each match (default 0, max 10).
        #[arg(short = 'C', long, default_value_t = 0)]
        context: usize,
    },
    /// Print only the code a symbol depends on: its declaration plus the items it uses.
    Slice {
        /// Symbol name (`Metrics::record`, `pkg.Func`), or a file with `--line`.
        target: String,
        /// 1-based line, when `target` is a file path.
        #[arg(long)]
        line: Option<u32>,
        /// 1-based column, when `target` is a file path.
        #[arg(long, default_value_t = 1)]
        character: u32,
        /// How many edges to follow from the seed.
        #[arg(long, default_value_t = 2)]
        depth: u32,
        /// Stop once the slice reaches this many bytes.
        #[arg(long, default_value_t = 24576)]
        max_bytes: usize,
        /// Perform intra-function backward data-flow and control-dependency slicing inside function body.
        #[arg(long, default_value_t = false)]
        dataflow: bool,
        /// Target line for intra-function data-flow slicing criterion (1-based line).
        #[arg(long)]
        target_line: Option<u32>,
        /// Target variable name for intra-function data-flow slicing criterion.
        #[arg(long)]
        target_var: Option<String>,
    },
    /// Analyze architectural dependencies, calculate coupling metrics, and detect cycles
    Dependencies {
        /// Scope: 'crates' (default) or 'modules'
        #[arg(long, default_value = "crates")]
        scope: String,
        /// Path to narrow scope
        #[arg(long)]
        path: Option<PathBuf>,
        /// Output JSON report
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Scan workspace for code duplications and Type-1/Type-2 code clones
    Duplicates {
        /// Minimum consecutive duplicated lines
        #[arg(long, default_value_t = 6)]
        min_lines: usize,
        /// Parameterized clone matching
        #[arg(long, default_value_t = true)]
        parameterized: bool,
        /// Type-3 gapped/reordered statement clone matching
        #[arg(long, default_value_t = false)]
        type3: bool,
        /// Maximum number of clone groups to display
        #[arg(long, default_value_t = 20)]
        max_groups: usize,
        /// Path to narrow scan
        #[arg(long)]
        path: Option<PathBuf>,
        /// Output JSON report
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Polyglot Structural AST Pattern Search across languages using metavariables ($name)
    #[command(alias = "struct-search")]
    StructuralSearch {
        /// AST Pattern, e.g. '$a.unwrap()' or 'errors.Wrap($err, $msg)'
        pattern: String,
        /// Path to narrow search
        #[arg(long)]
        path: Option<PathBuf>,
        /// Output JSON report
        #[arg(long, default_value_t = false)]
        json: bool,
    },
}
