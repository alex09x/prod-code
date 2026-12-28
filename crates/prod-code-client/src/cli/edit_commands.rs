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

/// Symbol-level refactoring and code action commands.
#[derive(Subcommand, Debug)]
pub enum EditCommands {
    /// List code actions (inline, extract, generate, rewrite, quick fixes) at a 1-based
    /// position or selection: prod-code assists <file> <line> <col> [--to LINE:COL]
    Assists {
        file: PathBuf,
        line: u32,
        col: u32,
        /// End of a selection as LINE:COL (1-based).
        #[arg(long)]
        to: Option<String>,
    },
    /// Apply one code action by id at a position or selection and write the edits locally:
    /// prod-code assist <file> <line> <col> <id> [--to LINE:COL] [--subtype N]
    Assist {
        file: PathBuf,
        line: u32,
        col: u32,
        id: String,
        #[arg(long)]
        to: Option<String>,
        #[arg(long)]
        subtype: Option<u64>,
    },
    /// Delete an unreferenced item at its 1-based declaration-name position. Go support is
    /// limited to ordinary unexported, non-generic functions or named value/pointer receiver
    /// methods with bodies. Interface obligations and embedding refuse; writes require remote
    /// compilation under the active Go build flags (not all platforms):
    /// prod-code safe-delete <file> <line> <col>
    SafeDelete { file: PathBuf, line: u32, col: u32 },
    /// Rename the symbol at 1-based <line> <col> across the workspace and apply the edits
    /// locally: prod-code rename <file> <line> <col> <new_name>
    Rename {
        file: PathBuf,
        line: u32,
        col: u32,
        new_name: String,
        /// At a field: rename its accessors too (`f()`, `get_f()`, `set_f()`, `f_mut()`).
        #[arg(long, default_value_t = false)]
        accessors: bool,
        /// Also rename the old name in comments and in the names of tests that exercise it.
        #[arg(long, default_value_t = false)]
        comments: bool,
        /// Write the rename even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Generate a Rust value or typed builder, checked by the analyzer before it is printed.
    /// Builders support named fields with ordinary lifetime/type/const parameters and bounds.
    /// Every field is required; Self-dependent bounds, macros and complex const expressions are refused.
    /// Preview only: no files are written. `--no-verify` prints an explicitly unverified draft.
    Fixture {
        /// The type to build.
        symbol: String,
        /// How deep to build nested workspace values (value mode only).
        #[arg(long, default_value_t = 2, conflicts_with = "builder")]
        depth: u32,
        /// Generate one typed setter per field and a build method instead of a value.
        #[arg(long)]
        builder: bool,
        /// Override the generated builder name (default: TypeBuilder).
        #[arg(long, requires = "builder")]
        builder_name: Option<String>,
        /// Skip the type check.
        #[arg(long, default_value_t = false)]
        no_verify: bool,
        /// The file that declares it, when the name is ambiguous.
        #[arg(long)]
        path: Option<String>,
        /// Generate realistic non-zero dummy test data instead of default empty/zero values.
        #[arg(long, default_value_t = false)]
        randomized: bool,
        /// Generate a test mock implementation with call tracking for an interface, trait, protocol or struct.
        #[arg(long, default_value_t = false, conflicts_with = "builder")]
        mock: bool,
        /// Explicit target language: rust, go, typescript, python, cpp, swift.
        #[arg(long = "lang")]
        language: Option<String>,
    },
    /// Rename a schema field across every language that spells it.
    SchemaRename {
        /// The field as the schema spells it (`order_id`).
        field: String,
        /// What it becomes (`trade_id`); spelled per language automatically.
        #[arg(long)]
        to: String,
        /// Only look under this directory.
        #[arg(long)]
        path: Option<String>,
        /// Another repository to rename in as part of the same change (repeatable): each is
        /// checked by its own analyzers, and `--apply` writes all of them or none.
        #[arg(long = "repo", value_name = "PATH")]
        repos: Vec<String>,
        /// `compile`: also run the Rust check (Mitts by default, Cargo with `[rust] runner = "cargo"`) on the result in a shadow of the workspace, and write
        /// only if the compiler accepts it too. Seconds rather than milliseconds.
        #[arg(long)]
        verify: Option<String>,
        /// Write the rename instead of only reporting it.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Allow a short name, many occurrences, and a result that does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
        /// Emit standard LSP WorkspaceEdit (documentChanges) JSON payload.
        #[arg(long = "workspace-edit", default_value_t = false)]
        workspace_edit: bool,
    },
    /// Change a declared type and report every site that no longer fits.
    MigrateType {
        /// The declaration by name, or a file with `--line`. A struct field is rarely in the
        /// workspace symbol index, so give it a position.
        symbol: String,
        /// The type it should become.
        #[arg(long = "to")]
        to: String,
        /// 1-based line, when the first argument is a file path.
        #[arg(long)]
        line: Option<u32>,
        /// 1-based column of the declared name, with `--line`.
        #[arg(long, default_value_t = 1)]
        character: u32,
        /// The file that declares it, when the name is ambiguous.
        #[arg(long)]
        path: Option<String>,
        /// Write language-idiomatic conversions where the old and new types meet.
        #[arg(long, default_value_t = false)]
        convert: bool,
        /// Transitively propagate type changes to downstream variables, parameters, and returns.
        #[arg(long, default_value_t = false)]
        transitive: bool,
        /// Write the declaration instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write the declaration while sites still do not fit.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Move a declaration into another module across polyglot languages, with the imports that keep it compiling.
    Move {
        /// The item, by name (`snake_case`, `Session::open_text`, `calculate`).
        symbol: String,
        /// The target module's file, e.g. `crates/x/src/fixture.rs` or `src/helpers.ts`. A file that does not exist
        /// yet is created and initialized.
        #[arg(long = "to")]
        to: String,
        /// The file that declares it, when the name is ambiguous.
        #[arg(long)]
        path: Option<String>,
        /// Its line in that file, when the file has several of the name (1-based).
        #[arg(long, requires = "path")]
        line: Option<u32>,
        /// `compile`: also run compiler check on the result in a shadow of the workspace, and write
        /// only if the compiler accepts it too (Rust only; seconds rather than milliseconds).
        #[arg(long)]
        verify: Option<String>,
        /// Write the move instead of only reporting it.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Move a method to the type of one of its parameters, swapping receiver and argument.
    MoveMethod {
        /// The file that declares the method.
        file: PathBuf,
        /// 1-based line of the method's name.
        line: u32,
        /// 1-based column of the method's name.
        col: u32,
        /// The parameter whose type the method moves to.
        #[arg(long = "to-param")]
        to_param: Option<String>,
        /// For an associated function (no `self`): the type it moves to.
        #[arg(long = "to-type")]
        to_type: Option<String>,
        /// Write the change instead of only reporting it.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when something blocks it or it does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Move a whole module to another parent (`a::b` becomes `c::b`), with its file, its
    /// submodules and every path to it.
    ///
    /// The `mod b;` line goes along with its attributes and gets the `#[cfg]` of the old parent.
    /// Imports, re-exports, macros, documentation, code for other builds and other crates of the
    /// workspace follow, and so do `super::` paths and those in `include_str!`.
    MoveModule {
        /// The module's file, e.g. `src/a/b.rs` or `src/a/b/mod.rs`.
        file: PathBuf,
        /// Where the module's file goes, e.g. `src/c/b.rs` or `src/c/b/mod.rs`. A parent
        /// that is not there yet is created.
        #[arg(long = "to")]
        to: PathBuf,
        /// `compile`: also run the Rust check (Mitts by default, Cargo with `[rust] runner = "cargo"`) on the result in a shadow of the workspace.
        #[arg(long)]
        verify: Option<String>,
        /// Write the move instead of only reporting it.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Change what a function takes, with its call sites: Rust reorders, adds and removes
    /// parameters; Go reorders, removes provably unused ones, adds typed literal parameters, or
    /// replaces one primitive result of an ordinary free function or named value/pointer receiver
    /// method.
    ///
    /// Rust: refuses changes to argument evaluation or destruction order (including possible
    /// Deref coercions). Select a trait method at its declaration or an implementation.
    /// Each implementation keeps its own parameter names and receiver. Unresolved calls,
    /// conditional implementations and documentation calls can block a write.
    ///
    /// Go (a `.go` file, through gopls v0.23.0): a permutation of the named parameters of a
    /// declared function or method, optionally omitting unused parameters. Grouped parameters
    /// (`a, b int`) move one by one; receivers stay as declared. `--returns` replaces only a
    /// single unnamed, unshadowed primitive result of an ordinary non-generic, non-variadic free
    /// function or named value/pointer receiver method, and requires the named parameter list to
    /// be exactly unchanged. A retained variadic parameter stays last; removing it removes its
    /// entire argument tail.
    /// Both body inspection and gopls references must prove every removed parameter unused.
    /// Dropped arguments must be literals or simple variables; calls, selectors, indexing,
    /// receives, conversions and operators are refused because their evaluation can matter.
    /// Every call and the declaration must match exactly, and the result is type-checked.
    /// Go additions retain every old parameter in order and use explicit primitive types with
    /// numeric/string/rune literals. Ordinary non-generic functions and named value/pointer
    /// receiver methods are supported. Method values/expressions, interface obligations,
    /// generic receivers, receiver-name capture, variadics, grouped-parameter interior insertion
    /// and combined changes refuse.
    /// Packages and test callers must compile on the node before preview or apply. This preserves
    /// the node's build flags and does not require Go on the client.
    /// Refused for Go without writing, whatever `--force` says: arbitrary added values,
    /// `--visibility`, `--async`, `--verify`, named/multiple/void/composite results, generic or
    /// variadic result changes, receiver methods with interface obligations or non-call references,
    /// shadowed primitive names, parameter changes combined with `--returns`, unnamed or `_`
    /// parameters, any generic removal,
    /// a generic function that has calls, a function used as a value, an unreconciled call,
    /// and uncertain argument reordering (`true`, `false` and `nil` count as variables).
    ChangeSignature {
        /// The function, by name (`validate_texts`, `Session::open_text`, `Price`, `Cart.Add`).
        symbol: String,
        /// One entry of the new parameter list, in order: `name` keeps it, `name: Type = expr`
        /// adds it (Go: primitive type and numeric/string/rune literal only); an omitted parameter
        /// is removed. Go requires proof
        /// that a removed parameter is unused and dropping its arguments is safe. Repeat the flag.
        #[arg(
            long = "param",
            required_unless_present = "remove_all",
            conflicts_with = "remove_all"
        )]
        params: Vec<String>,
        /// Explicitly request an empty parameter list. The same removal safety checks apply.
        #[arg(long, conflicts_with = "params")]
        remove_all: bool,
        /// Rust: the return type it should have; `()` removes it. Go: replaces one existing,
        /// unnamed, unshadowed primitive result of an ordinary non-generic, non-variadic free
        /// function or named value/pointer receiver method;
        /// parameters must be listed exactly as declared and Go compiler verification always runs
        /// remotely.
        #[arg(long)]
        returns: Option<String>,
        /// Rust only: its visibility, `pub`, `pub(crate)`, `pub(super)`, or `private`.
        #[arg(long)]
        visibility: Option<String>,
        /// Rust only: `true` makes it `async` and awaits every call; `false` takes both away.
        #[arg(long = "async")]
        asyncness: Option<bool>,
        /// The file that declares it, when the name is ambiguous.
        #[arg(long)]
        path: Option<String>,
        /// Rust only: `compile` also runs the Rust check (Mitts by default, Cargo with `[rust] runner = "cargo"`) on the result in a shadow of the
        /// workspace, and writes only if the compiler accepts it too. Seconds rather than
        /// milliseconds. Refused for Go before anything is written.
        #[arg(long)]
        verify: Option<String>,
        /// Write the change instead of only reporting it.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Rust: override body-use/compiler errors; never incomplete references or effect-order
        /// checks. Overrides no Go refusal.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Structural search and replace across the workspace: `pattern ==>> replacement`.
    Codemod {
        /// The rule, for example `$a.unwrap() ==>> $a.expect("invariant")`.
        rule: String,
        /// A file used to resolve the paths the pattern mentions.
        #[arg(long)]
        path: Option<String>,
        /// Write the edits into the checkout instead of only reporting them.
        #[arg(long, default_value_t = false)]
        apply: bool,
    },
}
