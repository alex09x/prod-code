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

/// Class-level refactoring commands.
#[derive(Subcommand, Debug)]
pub enum ClassCommands {
    /// Make a parameter generic: its concrete type becomes a bounded type parameter.
    Generify {
        /// The function by name, or a file with `--line`.
        symbol: String,
        /// The parameter to make generic.
        #[arg(long)]
        param: String,
        /// The trait bound, such as `AsRef<[u32]>`.
        #[arg(long, default_value = "")]
        bound: String,
        /// The new type parameter's name.
        #[arg(long = "as", default_value = "T")]
        type_param: String,
        /// 1-based line, when the first argument is a file path.
        #[arg(long)]
        line: Option<u32>,
        /// 1-based column of the function's name, with `--line`.
        #[arg(long, default_value_t = 1)]
        character: u32,
        /// Optional explicit file path.
        #[arg(long)]
        path: Option<String>,
        /// Optional explicit function name.
        #[arg(long)]
        function: Option<String>,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Invert a predicate, a bool field or a bool variable: a new name, the opposite meaning, and
    /// every use unchanged in effect.
    InvertBoolean {
        /// The function by name, or a file with `--line` (needed for a field or a variable).
        symbol: String,
        /// The new name.
        #[arg(long = "to")]
        new_name: String,
        /// 1-based line, when the first argument is a file path.
        #[arg(long)]
        line: Option<u32>,
        /// 1-based column of the function's name, with `--line`.
        #[arg(long, default_value_t = 1)]
        character: u32,
        /// Optional path to the file when symbol is just a function name.
        #[arg(long)]
        path: Option<String>,
        /// Optional function name.
        #[arg(long)]
        function: Option<String>,
        /// `compile`: also run the Rust check (Mitts by default, Cargo with `[rust] runner = "cargo"`) on the result in a shadow of the workspace.
        #[arg(long)]
        verify: Option<String>,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Turn an associated function into a method, with every call site.
    ConvertToMethod {
        /// The function by name (`Type::function`), or a file with `--line`.
        symbol: String,
        /// 1-based line, when the first argument is a file path.
        #[arg(long)]
        line: Option<u32>,
        /// 1-based column of the function's name, with `--line`.
        #[arg(long, default_value_t = 1)]
        character: u32,
        /// The file that declares it, when the name is ambiguous.
        #[arg(long)]
        path: Option<String>,
        /// Name of the function to convert to method.
        #[arg(long)]
        method: Option<String>,
        /// Optional class or struct name declaring the function.
        #[arg(long)]
        class: Option<String>,
        /// `compile`: also run compiler check on the result in a shadow of the workspace.
        #[arg(long)]
        verify: Option<String>,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Inline a parameter every caller passes the same constant for: the value moves into the body.
    InlineParameter {
        /// The file that declares the function.
        file: PathBuf,
        /// 1-based line of the parameter's name.
        #[arg(default_value = None)]
        line: Option<u32>,
        /// 1-based column of the parameter's name.
        #[arg(default_value = None)]
        col: Option<u32>,
        /// Function name.
        #[arg(long)]
        function: Option<String>,
        /// Parameter name to inline.
        #[arg(long)]
        param: Option<String>,
        /// `compile`: also run compiler check on the result in a shadow of the workspace.
        #[arg(long)]
        verify: Option<String>,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when a reference is not a call or the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Move some fields of a struct or class, with the methods that use only them, into a helper type it holds.
    ExtractDelegate {
        /// The file that declares the struct or class.
        file: PathBuf,
        /// 1-based line of the `struct`/`class` keyword.
        #[arg(default_value = None)]
        line: Option<u32>,
        /// 1-based column on that line.
        #[arg(default_value = None)]
        col: Option<u32>,
        /// Name of the struct or class (alternative to line/col).
        #[arg(long, aliases = ["class", "type"])]
        symbol: Option<String>,
        /// The fields that move, comma-separated.
        #[arg(long, value_delimiter = ',')]
        fields: Vec<String>,
        /// The methods that move with them, comma-separated.
        #[arg(long, value_delimiter = ',', default_value = "")]
        methods: Vec<String>,
        /// Name of the helper type.
        #[arg(long)]
        name: String,
        /// Name of the field that holds it.
        #[arg(long)]
        field: String,
        /// `compile`: also run compiler check on the result in a shadow of the workspace.
        #[arg(long)]
        verify: Option<String>,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Extract a Rust trait from named inherent methods, imported where they are called.
    ///
    /// Preserves ordinary lifetime/type/const parameters, bounds and method generics.
    /// Attributed impls, conditional methods, Self-dependent impl bounds, opaque impl Trait
    /// returns, macros, specialization and existing trait impls are refused even with force.
    /// Caller type annotations are not migrated.
    ExtractTrait {
        /// The file that holds the `impl` block.
        file: PathBuf,
        /// 1-based line of the `impl` header (or any line inside the block).
        line: u32,
        /// 1-based column on that line.
        col: u32,
        /// The methods that move into the trait, comma-separated.
        #[arg(long, value_delimiter = ',')]
        methods: Vec<String>,
        /// Name of the new trait.
        #[arg(long)]
        name: String,
        /// Do not migrate caller type annotations from concrete type to extracted trait.
        #[arg(long = "no-migrate-callers", default_value_t = false)]
        no_migrate_callers: bool,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Turn a loop that only builds up an accumulator into an iterator chain or functional expression across polyglot languages.
    LoopToIterator {
        /// The file that holds the loop.
        file: PathBuf,
        /// 1-based line of the `for`.
        line: Option<u32>,
        /// 1-based column on that line.
        col: Option<u32>,
        /// Symbol or function/accumulator name identifying the loop.
        #[arg(long)]
        symbol: Option<String>,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Turn a method that never uses `self` into an associated function, with every call site.
    MakeStatic {
        /// The method by name (`Type::method`), or a file with `--line`.
        symbol: String,
        /// 1-based line, when the first argument is a file path.
        #[arg(long)]
        line: Option<u32>,
        /// 1-based column of the method's name, with `--line`.
        #[arg(long, default_value_t = 1)]
        character: u32,
        /// The file that declares it, when the name is ambiguous.
        #[arg(long)]
        path: Option<String>,
        /// Name of the method to make static.
        #[arg(long)]
        method: Option<String>,
        /// Optional class or struct name declaring the method.
        #[arg(long)]
        class: Option<String>,
        /// `compile`: also run compiler check on the result in a shadow of the workspace.
        #[arg(long)]
        verify: Option<String>,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when a receiver with effects would be dropped or it does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Wrap what a function returns in Option, Result, Promise, or Pointer across languages; callers that can propagate get `?` or `await`.
    WrapReturn {
        /// The function by name, or a file with `--line`.
        symbol: String,
        /// `option`, `result`, `promise`, `pointer`, or a custom envelope type name.
        #[arg(long)]
        wrapper: String,
        /// Optional constructor or factory expression for wrapping returned values.
        #[arg(long)]
        constructor: Option<String>,
        /// For `result`: the error type, such as `anyhow::Error` or `Error`.
        #[arg(long)]
        error: Option<String>,
        /// The file that declares it.
        #[arg(long)]
        path: Option<String>,
        /// Optional function name (when symbol argument is a file).
        #[arg(long)]
        function: Option<String>,
        /// 1-based line, when the first argument is a file path.
        #[arg(long)]
        line: Option<u32>,
        /// 1-based column of the function's name, with `--line`.
        #[arg(long, default_value_t = 1)]
        character: u32,
        /// `compile`: also run compiler check on the result in a shadow of the workspace.
        #[arg(long)]
        verify: Option<String>,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when a caller cannot propagate or the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
}
