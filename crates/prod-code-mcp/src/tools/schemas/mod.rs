/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

pub mod advanced_refactoring;
pub mod analysis;
pub mod execution;
pub mod navigation;
pub mod refactoring;
#[cfg(test)]
mod runner_tests;
pub mod types;
pub mod utility;

pub use types::{
    COMPILE_DESCRIPTION, POSITION_ARGUMENTS, SYMBOL_ADDRESSABLE, WORKSPACE_SELECTABLE,
    WORKSPACE_SELECTABLE_MUTATIONS, WORKSPACE_SELECTOR_DESCRIPTION, is_workspace_selectable,
    relax_position_schema,
};

use crate::protocol::McpTool;

pub fn build_tools_raw() -> Vec<McpTool> {
    let mut tools = Vec::new();
    tools.extend(execution::execution_tools());
    tools.extend(navigation::navigation_tools());
    tools.extend(refactoring::refactoring_tools());
    tools.extend(advanced_refactoring::advanced_refactoring_tools());
    tools.extend(analysis::analysis_tools());
    tools.extend(utility::utility_tools());
    tools.push(super::workflow::tool_schema());

    for tool in &mut tools {
        if let Some(properties) = tool
            .input_schema
            .get_mut("properties")
            .and_then(|v| v.as_object_mut())
        {
            for key in POSITION_ARGUMENTS {
                if let Some(property) = properties.get_mut(key) {
                    property["minimum"] = serde_json::json!(1);
                    property["maximum"] = serde_json::json!(u32::MAX);
                }
            }
            for key in ["end_line", "end_character"] {
                if let Some(description) = properties
                    .get_mut(key)
                    .and_then(|p| p.get_mut("description"))
                    && let Some(text) = description.as_str()
                {
                    *description = serde_json::json!(format!(
                        "{text}; supply both end_line and end_character, with the end at or after the start"
                    ));
                }
            }
        }
        if SYMBOL_ADDRESSABLE.contains(&tool.name.as_str()) {
            relax_position_schema(&mut tool.input_schema);
        }
        if is_workspace_selectable(&tool.name)
            && let Some(properties) = tool
                .input_schema
                .get_mut("properties")
                .and_then(|v| v.as_object_mut())
        {
            properties.entry("workspace").or_insert_with(|| {
                serde_json::json!({
                    "type": "string",
                    "description": WORKSPACE_SELECTOR_DESCRIPTION
                })
            });
        }
    }
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `schema` and every schema inside it: what `properties` names and what is nested deeper.
    fn property_names(schema: &serde_json::Value, out: &mut Vec<String>) {
        match schema {
            serde_json::Value::Object(map) => {
                for (key, value) in map {
                    if key == "properties"
                        && let Some(properties) = value.as_object()
                    {
                        out.extend(properties.keys().cloned());
                    }
                    property_names(value, out);
                }
            }
            serde_json::Value::Array(items) => {
                items.iter().for_each(|item| property_names(item, out));
            }
            _ => {}
        }
    }

    /// zod 4.0 reads `value.constructor` to tell a plain object, so Gemini CLI refused the whole
    /// catalog over one argument called `constructor` (#2327).
    #[test]
    fn no_argument_is_named_like_a_property_every_javascript_object_has() {
        for tool in build_tools_raw() {
            let mut names = Vec::new();
            property_names(&tool.input_schema, &mut names);
            for name in &names {
                assert!(
                    ![
                        "constructor",
                        "prototype",
                        "__proto__",
                        "toString",
                        "valueOf"
                    ]
                    .contains(&name.as_str()),
                    "{} has an argument `{name}`",
                    tool.name
                );
            }
        }
    }
}
