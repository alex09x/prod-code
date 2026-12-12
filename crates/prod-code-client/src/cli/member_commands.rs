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

/// Member and hierarchy refactoring commands.
#[derive(Subcommand, Debug)]
pub enum MemberCommands {
    /// Extract the selection into a new function and replace duplicates across TS, Python, Go, C++, Swift, and Rust.
    ExtractFunction {
        /// The file that holds the selection.
        file: PathBuf,
        /// 1-based line where the selection starts.
        line: u32,
        /// 1-based column where the selection starts.
        col: u32,
        /// End of the selection as LINE:COL (1-based, just past it).
        #[arg(long)]
        to: String,
        /// Name of the new function.
        #[arg(long)]
        name: String,
        /// Extract the selection alone; leave the same code elsewhere as it is.
        #[arg(long, default_value_t = false)]
        no_duplicates: bool,
        /// Also take copies that differ only in literals; each differing literal becomes a
        /// parameter of the new function.
        #[arg(long, default_value_t = false)]
        parameterize: bool,
        /// Also look for copies across the crate or workspace's other files.
        #[arg(long, default_value_t = false)]
        other_files: bool,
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
    /// Introduce a variable for an expression and replace every occurrence in the function.
    IntroduceVariable {
        /// The file that holds the expression.
        file: PathBuf,
        /// 1-based line where the selection starts.
        line: u32,
        /// 1-based column where the selection starts.
        col: u32,
        /// End of the selection as LINE:COL (1-based, just past the expression).
        #[arg(long)]
        to: String,
        /// Name of the new variable.
        #[arg(long)]
        name: String,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Replace constructor and raw struct instantiations with a named static factory method.
    ReplaceConstructorWithFactory {
        /// File that declares the struct or class
        file: PathBuf,
        /// Name of the struct or class
        #[arg(long)]
        type_name: String,
        /// Name of the factory method (default: language convention, e.g. "new", "create")
        #[arg(long)]
        name: Option<String>,
        /// Verify with compiler check
        #[arg(long)]
        verify: Option<String>,
        /// Apply the changes to disk
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Force apply even if analyzer warnings/errors occur
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Replace constructor and raw struct instantiations with a fluent builder pattern.
    ReplaceConstructorWithBuilder {
        /// File that declares the struct or class
        file: PathBuf,
        /// Name of the struct or class
        #[arg(long)]
        type_name: String,
        /// Name of the builder type (default: "<Type>Builder")
        #[arg(long)]
        name: Option<String>,
        /// Verify with compiler check
        #[arg(long)]
        verify: Option<String>,
        /// Apply the changes to disk
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Force apply even if analyzer warnings/errors occur
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Pull up members (methods, fields, constants) from a subclass or sub-trait into its superclass or super-trait.
    PullUp {
        /// File that declares the subclass or sub-trait
        file: PathBuf,
        /// Name of the subclass, derived class, or sub-trait
        #[arg(long)]
        class: String,
        /// Names of members to pull up (comma-separated)
        #[arg(long, value_delimiter = ',')]
        members: Vec<String>,
        /// Optional name of the superclass (auto-detected from inheritance if omitted)
        #[arg(long = "target-class")]
        target_class: Option<String>,
        /// Do not clean up duplicate members in sibling subclasses
        #[arg(long, default_value_t = false)]
        no_clean_siblings: bool,
        /// Verify with compiler check
        #[arg(long)]
        verify: Option<String>,
        /// Apply the changes to disk
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Force apply even if warnings or non-fatal diagnostics occur
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Push down members (methods, fields, constants) from a superclass or super-trait into its subclasses or sub-traits.
    PushDown {
        /// File that declares the superclass or super-trait
        file: PathBuf,
        /// Name of the superclass, base class, or super-trait
        #[arg(long)]
        class: String,
        /// Names of members to push down (comma-separated)
        #[arg(long, value_delimiter = ',')]
        members: Vec<String>,
        /// Optional list of specific subclass names to push down to (all discovered subclasses if omitted)
        #[arg(long = "target-classes", value_delimiter = ',')]
        target_classes: Vec<String>,
        /// Verify with compiler check
        #[arg(long)]
        verify: Option<String>,
        /// Apply the changes to disk
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Force apply even if warnings or non-fatal diagnostics occur
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Replace inheritance with composition and delegation.
    #[command(alias = "replace-inheritance")]
    ReplaceInheritanceWithDelegation {
        /// File that declares the subclass
        file: PathBuf,
        /// Name of the subclass to refactor
        #[arg(long = "sub-type", visible_alias = "class")]
        sub_type: String,
        /// Optional name of the base class to decouple from (auto-detected if omitted)
        #[arg(long = "base-type")]
        base_type: Option<String>,
        /// Optional name for the delegate field (defaults to base class name)
        #[arg(long = "field-name")]
        field_name: Option<String>,
        /// Optional explicit list of method names to forward (auto-discovered if omitted)
        #[arg(long, value_delimiter = ',')]
        methods: Vec<String>,
        /// Verify with compiler check
        #[arg(long)]
        verify: Option<String>,
        /// Apply the changes to disk
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Force apply even if warnings or non-fatal diagnostics occur
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Replace conditional logic (switch/match/if-else) with polymorphism.
    #[command(alias = "replace-conditional")]
    ReplaceConditionalWithPolymorphism {
        /// File that holds the conditional statement
        file: PathBuf,
        /// 1-based line of the switch/match/if statement
        #[arg(long)]
        line: u32,
        /// 1-based column of the switch/match/if statement
        #[arg(long)]
        character: u32,
        /// Name of the base class, interface, protocol, or trait
        #[arg(long = "base-name", visible_alias = "base")]
        base_name: String,
        /// Name of the polymorphic method to generate
        #[arg(long = "method-name", visible_alias = "method")]
        method_name: String,
        /// Optional method parameters (comma-separated, e.g. "amount: number")
        #[arg(long, value_delimiter = ',')]
        params: Vec<String>,
        /// Optional return type of the method
        #[arg(long = "return-type")]
        return_type: Option<String>,
        /// Optional target variable to invoke method on
        #[arg(long = "target-var")]
        target_var: Option<String>,
        /// Verify with compiler check
        #[arg(long)]
        verify: Option<String>,
        /// Apply the changes to disk
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Force apply even if warnings or non-fatal diagnostics occur
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Extract an interface, protocol, or abstract class from a class or struct.
    ExtractInterface {
        /// File that declares the class or struct
        file: PathBuf,
        /// Name of the class or struct to extract an interface from
        #[arg(long = "symbol", visible_alias = "type")]
        symbol: String,
        /// Name of the new interface, protocol, or abstract class
        #[arg(long = "name", visible_alias = "interface")]
        name: String,
        /// Optional subset of method names to include (comma-separated, defaults to all public methods)
        #[arg(long, value_delimiter = ',')]
        methods: Vec<String>,
        /// 1-based line of the type declaration
        #[arg(long)]
        line: Option<u32>,
        /// 1-based column of the type declaration
        #[arg(long)]
        character: Option<u32>,
        /// Do not migrate caller type annotations across the workspace to the extracted interface
        #[arg(long = "no-migrate-callers", default_value_t = false)]
        no_migrate_callers: bool,
        /// Verify with compiler check
        #[arg(long)]
        verify: Option<String>,
        /// Apply the changes to disk
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Force apply even if warnings or non-fatal diagnostics occur
        #[arg(long, default_value_t = false)]
        force: bool,
    },
    /// Promote an expression in a method into a field of its type, initialised wherever the
    /// type is built.
    ExtractField {
        /// The file the selection is in.
        file: PathBuf,
        /// 1-based line where the expression starts.
        line: Option<u32>,
        /// 1-based column where it starts.
        character: Option<u32>,
        /// Where it ends, as `LINE:COL` (the column is exclusive).
        #[arg(long = "to")]
        to: Option<String>,
        /// Selection range as `START_LINE:START_COL-END_LINE:END_COL`.
        #[arg(long)]
        range: Option<String>,
        /// Expression text to extract if line/col not given.
        #[arg(long)]
        expression: Option<String>,
        /// What the new field is called.
        #[arg(long)]
        name: String,
        /// The field's type.
        #[arg(long = "type")]
        ty: Option<String>,
        /// What every construction site initialises it with (default: the expression).
        #[arg(long)]
        init: Option<String>,
        /// Read the field at every identical occurrence in the method, not only the selection.
        #[arg(long, default_value_t = false)]
        replace_all: bool,
        /// `compile`: also run the Rust check (Mitts by default, Cargo with `[rust] runner = "cargo"`) on the result in a shadow of the workspace, and write
        /// only if the compiler accepts it too. Seconds rather than milliseconds.
        #[arg(long)]
        verify: Option<String>,
        /// Write the change instead of only reporting.
        #[arg(long, default_value_t = false)]
        apply: bool,
        /// Write even when a pattern would break or the result does not compile.
        #[arg(long, default_value_t = false)]
        force: bool,
    },
}
