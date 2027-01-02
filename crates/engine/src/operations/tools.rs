//! The tools that the user keeps between projects.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_mill::{CutterSettings, DrillSettings, FinisherSettings, MillSettings};

use super::{ChangeSettings, Done, Effect, Operation};
use crate::error::OperationError;
use crate::session::Session;

/// Most characters in the name of a tool.
const LONGEST_NAME: usize = 60;

/// The place of a tool in the settings of the milling machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolPlace {
    /// The cutter that removes most of the material, `mill.cutter`.
    Cutter,
    /// The cutter for the final surface, `mill.finisher`.
    Finisher,
    /// The drill, `mill.drill`.
    Drill,
}

/// A tool with its sizes and its speeds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KeptTool {
    /// It removes most of the material.
    Cutter(CutterSettings),
    /// It makes the final surface.
    Finisher(FinisherSettings),
    /// It drills.
    Drill(DrillSettings),
}

impl KeptTool {
    /// The tool that some settings have in a place.
    pub fn of(settings: &MillSettings, place: ToolPlace) -> Self {
        match place {
            ToolPlace::Cutter => Self::Cutter(settings.cutter),
            ToolPlace::Finisher => Self::Finisher(settings.finisher),
            ToolPlace::Drill => Self::Drill(settings.drill),
        }
    }

    /// Its place in the settings.
    pub fn place(&self) -> ToolPlace {
        match self {
            Self::Cutter(_) => ToolPlace::Cutter,
            Self::Finisher(_) => ToolPlace::Finisher,
            Self::Drill(_) => ToolPlace::Drill,
        }
    }

    fn put(self, settings: &mut MillSettings) {
        match self {
            Self::Cutter(tool) => settings.cutter = tool,
            Self::Finisher(tool) => settings.finisher = tool,
            // Whoever takes a drill out of the library wants to drill.
            Self::Drill(tool) => {
                settings.drill = DrillSettings {
                    is_used: true,
                    ..tool
                }
            }
        }
    }
}

/// The tools of the user, by their names. They do not belong to a document: the host keeps them,
/// and gives them to each [`Session`].
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ToolLibrary(BTreeMap<String, KeptTool>);

impl ToolLibrary {
    /// The tools in the order of their names.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &KeptTool)> {
        self.0.iter().map(|(name, tool)| (name.as_str(), tool))
    }

    /// The tool with this name.
    pub fn get(&self, name: &str) -> Option<&KeptTool> {
        self.0.get(name)
    }

    fn find(&self, name: &str) -> Result<KeptTool, OperationError> {
        let missing = || OperationError::NoSuchTool {
            name: name.to_owned(),
            existing: self.0.keys().cloned().collect(),
        };
        self.get(name).copied().ok_or_else(missing)
    }
}

/// Lists the tools of the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListTools {}

/// Keeps a tool of the current settings in the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KeepTool {
    /// A new name, such as `6 mm flat, plywood`. Speeds depend on the material, so it helps to name it
    /// too. A tool that has the name already is not replaced.
    pub name: String,
    /// Which tool of the current settings.
    pub place: ToolPlace,
}

/// Uses a tool of the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UseTool {
    /// Its name in the library, see `list_tools`.
    pub name: String,
}

/// Removes a tool from the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ForgetTool {
    /// Its name in the library, see `list_tools`.
    pub name: String,
}

/// The tools of the library.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ToolList {
    /// The tools in the order of their names.
    pub tools: Vec<NamedTool>,
}

/// A tool of the library.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct NamedTool {
    /// Its name.
    pub name: String,
    /// Its place in the settings, its sizes and its speeds.
    pub tool: KeptTool,
}

impl ToolList {
    fn new(library: &ToolLibrary) -> Self {
        let named = |(name, tool): (&str, &KeptTool)| NamedTool {
            name: name.to_owned(),
            tool: *tool,
        };
        Self {
            tools: library.iter().map(named).collect(),
        }
    }
}

impl Operation for ListTools {
    type Response = ToolList;
    const NAME: &'static str = "list_tools";
    const SUMMARY: &'static str = "Lists the milling tools that the user keeps between projects, with their sizes and speeds.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<ToolList, OperationError> {
        Ok(ToolList::new(&session.tools))
    }
}

impl Operation for KeepTool {
    type Response = ToolList;
    const NAME: &'static str = "keep_tool";
    const SUMMARY: &'static str = "Keeps a milling tool of the current settings under a new name, for this and other projects.";
    // The document stays as it is, and `forget_tool` takes it back.
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<ToolList, OperationError> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > LONGEST_NAME {
            return Err(OperationError::Name {
                limit: LONGEST_NAME,
            });
        }
        if session.tools.get(name).is_some() {
            return Err(OperationError::ToolExists {
                name: name.to_owned(),
            });
        }
        let tool = KeptTool::of(&session.settings().mill, self.place);
        session.tools.0.insert(name.to_owned(), tool);
        Ok(ToolList::new(&session.tools))
    }
}

impl Operation for UseTool {
    type Response = Done;
    const NAME: &'static str = "use_tool";
    const SUMMARY: &'static str = "Puts a tool of the library into the settings of the milling machine, in the place that it was kept from.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, monitor: &dyn Monitor) -> Result<Done, OperationError> {
        let mut settings = session.settings().clone();
        session.tools.find(&self.name)?.put(&mut settings.mill);
        ChangeSettings { settings }.run(session, monitor)
    }
}

impl Operation for ForgetTool {
    type Response = ToolList;
    const NAME: &'static str = "forget_tool";
    const SUMMARY: &'static str = "Removes a tool from the library. The settings stay as they are.";
    const EFFECT: Effect = Effect::Destructive;
    const IS_IDEMPOTENT: bool = false;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<ToolList, OperationError> {
        session.tools.find(&self.name)?;
        session.tools.0.remove(&self.name);
        Ok(ToolList::new(&session.tools))
    }
}
