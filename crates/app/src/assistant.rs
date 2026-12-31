//! What an AI may do with the document, once the user lets it: the assistant of the browser, or
//! Claude in the [`chat`](crate::chat).
//!
//! The tools are the operations of `engine`. Those that take long go to the workers, like a job of
//! the user. There are no tools that throw work away or that save files: the user does that.

use serde_json::{Value, json};
use slicerin_engine::{
    ClearSelection, DrawLayer, DrawObjects, Effect, GetRecipe, GetSelection, GetSettings,
    InspectObject, ListObjects, ListTools, Operation, Select, catalogue,
};

/// The tool that does what the button for slicing does.
pub const SLICE: &str = "slice_objects";

/// Identifies a request of the assistant.
pub type RequestId = u32;

/// What a tool returned, or why it did not work.
pub type Answer = Result<Value, String>;

/// A tool for an assistant.
#[derive(Debug, Clone, PartialEq)]
pub struct Tool {
    /// Its name.
    pub name: &'static str,
    /// What it does.
    pub description: &'static str,
    /// JSON Schema of the request.
    pub request: Value,
    /// Whether it leaves the document as it is.
    pub is_read_only: bool,
}

/// Operations that this page does in another way, or that need a plan or files.
const LEFT_OUT: [&str; 11] = [
    "export_failure",
    "make_photo_sheet",
    "check_photos",
    "save_job",
    "import_model",
    "export_model",
    "draw_objects",
    "draw_layer",
    "plan_objects",
    "verify_plan",
    "write_gcode",
];

/// Operations whose answer is a picture.
const PICTURES: [&str; 2] = [DrawObjects::NAME, DrawLayer::NAME];

/// The field of [`DrawLayer`] that [`investigate`](crate::investigate) fills in.
pub const PLAN: &str = "plan";

/// All tools, always in the same order.
pub fn tools() -> Vec<Tool> {
    let operations = catalogue().into_iter();
    let operations = operations
        .filter(|entry| entry.effect != Effect::Destructive && !LEFT_OUT.contains(&entry.name));
    let mut tools: Vec<Tool> = operations
        .map(|entry| Tool {
            name: entry.name,
            description: entry.summary,
            request: entry.request.into(),
            is_read_only: entry.effect == Effect::ReadOnly,
        })
        .collect();
    tools.push(Tool {
        name: SLICE,
        description: "Slices all objects with the current settings and shows the layers to the \
                      user, who can save the G-code. Returns time, material and warnings.",
        request: json!({ "type": "object", "properties": {}, "additionalProperties": false }),
        is_read_only: true,
    });
    tools
}

/// The tools for the chat, which can also show pictures to the model.
pub fn chat_tools() -> Vec<Tool> {
    let mut tools = tools();
    let operations = catalogue().into_iter();
    for entry in operations.filter(|entry| PICTURES.contains(&entry.name)) {
        let mut tool = Tool {
            name: entry.name,
            description: entry.summary,
            request: entry.request.into(),
            is_read_only: true,
        };
        if tool.name == DrawLayer::NAME {
            // The document as it is now is planned for each picture.
            tool.description = "Plans all objects with the current settings and draws the lines of \
                                one layer from above. Takes as long as slicing.";
            if let Some(fields) = tool.request["properties"].as_object_mut() {
                fields.remove(PLAN);
            }
            if let Some(names) = tool.request["required"].as_array_mut() {
                names.retain(|name| name != PLAN);
            }
        }
        tools.push(tool);
    }
    tools
}

/// Tools that only look up what is known, whatever the size of the models is. The workers have no library of
/// tools.
const QUICK: [&str; 8] = [
    // The selection is that of the page, and not of a worker.
    ClearSelection::NAME,
    GetSelection::NAME,
    Select::NAME,
    GetRecipe::NAME,
    GetSettings::NAME,
    InspectObject::NAME,
    ListObjects::NAME,
    ListTools::NAME,
];

/// Whether a tool may take so long, at least for large models, that the interface cannot wait for
/// it. New tools that look at something count as slow until they are known to be quick. Those that
/// change the document are not here: the session [defers](slicerin_engine::Session::defer_scans)
/// what takes long in them.
pub fn is_slow(name: &str) -> bool {
    is_read_only(name) && !QUICK.contains(&name)
}

/// Whether a tool only looks, so that the user need not hear about it.
pub fn is_read_only(name: &str) -> bool {
    let mut tools = chat_tools().into_iter();
    tools.any(|tool| tool.name == name && tool.is_read_only)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use slicerin_engine::CompareAlternatives;

    use super::*;

    #[test]
    fn the_tools_cannot_throw_work_away() {
        let tools = tools();
        let has = |name: &str| tools.iter().any(|tool| tool.name == name);
        for name in [
            SLICE,
            CompareAlternatives::NAME,
            "section_object",
            "undo_change",
        ] {
            assert!(has(name), "{name}");
        }
        for name in ["create_document", "open_job", "write_gcode"] {
            assert!(!has(name), "{name}");
        }
        // The interface never waits for a tool that looks at a model.
        for name in [
            "list_faces",
            "check_object",
            "draw_objects",
            CompareAlternatives::NAME,
        ] {
            assert!(is_slow(name), "{name}");
        }
        for name in QUICK.iter().chain(&["create_object", "undo_change"]) {
            assert!(!is_slow(name) && has(name), "{name}");
        }
        // An operation with another name would be offered again.
        let all = catalogue();
        for name in LEFT_OUT {
            assert!(all.iter().any(|entry| entry.name == name), "{name}");
        }
    }
}
