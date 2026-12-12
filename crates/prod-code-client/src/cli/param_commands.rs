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

/// Field and parameter refactoring commands.
#[derive(Subcommand, Debug)]
pub enum ParamCommands {
    /// Make a public field private and turn every access to it outside its file into a getter or
    /// setter call.
    EncapsulateField {
        /// The field by name (`Type::field`), or a file with `--line`.
        symbol: String,
        /// 1-based line, when the first argument is a file path.
        #[arg(long)]
        line: Option<u32>,
        /// 1-based column of the field's name, with `--line`.
        #[arg(long, default_value_t = 1)]
        character: u32,
        /// The file that declares it, when the name is ambiguous.
        #[arg(long)]
        path: Option<String>,
        /// Name of the field to encapsulate, when symbol is a class or file.
        #[arg(long)]
        field: Option<String>,
        /// Optional class or struct name declaring the field.
        #[arg(long)]
        class: Option<String>,
        /// Return the field by value (`true`, it must be `Copy`) or by reference (`false`).
        #[arg(long)]
        by_value: Option<bool>,
        /// `compile`: also run the Rust check (Mitts by default, Cargo with `[rust] runner = "cargo"`) on the result in a shadow of the workspace, and write
        /// only if the compiler accepts it too. Seconds rather than milliseconds.
        #[arg(long)]
        verify: Option<String>,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when a use cannot be rewritten or the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Promote an expression in a function body into a parameter, passed at every call site
    /// (Rust, TypeScript, JavaScript, Python, Go, C, C++, Swift).
    ExtractParameter {
        /// The file the selection is in.
        file: PathBuf,
        /// 1-based line where the expression starts.
        line: u32,
        /// 1-based column where it starts.
        character: u32,
        /// Where it ends, as `LINE:COL` (the column is exclusive).
        #[arg(long = "to")]
        to: String,
        /// What the new parameter is called.
        #[arg(long)]
        name: String,
        /// The parameter's type, when the analyzer gives none.
        #[arg(long = "type")]
        ty: Option<String>,
        /// Replace every identical occurrence in the body, not only the selection.
        #[arg(long, default_value_t = false)]
        replace_all: bool,
        /// `compile` (Rust files only): also run the Rust check (Mitts by default, Cargo with `[rust] runner = "cargo"`) on the result in a shadow of the
        /// workspace, and write only if the compiler accepts it too. Seconds rather than
        /// milliseconds.
        #[arg(long)]
        verify: Option<String>,
        /// Write the change instead of only reporting it.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Bundle parameters into one object, updating the body and call sites
    /// (Rust, TypeScript, JavaScript, Python, Go, C, C++, Swift).
    /// JavaScript uses a plain object and syntax diagnostics; unsafe call shapes are refused.
    ParameterObject {
        /// The function, by name (`move_item`, `Session::open_text`, `Canvas.draw`).
        symbol: String,
        /// A parameter to bundle, by the name the declaration gives it. Repeat the flag.
        #[arg(long = "param", required = true)]
        params: Vec<String>,
        /// The new type's name, UpperCamelCase; JavaScript uses it only to derive the binding.
        #[arg(long)]
        name: String,
        /// What the new parameter is called in the body (default: the name in snake_case, or in
        /// lowerCamelCase in TypeScript, JavaScript, Go and Swift).
        #[arg(long)]
        binding: Option<String>,
        /// The file that declares it, when the name is ambiguous.
        #[arg(long)]
        path: Option<String>,
        /// `compile`: also run the Rust check (Mitts by default, Cargo with `[rust] runner = "cargo"`) on the result in a shadow of the workspace, and write
        /// only if the compiler accepts it too. Rust only; seconds rather than milliseconds.
        #[arg(long)]
        verify: Option<String>,
        /// Write the change instead of only reporting it.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
}
