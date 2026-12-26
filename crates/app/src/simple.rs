//! Tools for a small model on a server of the user.
//!
//! The tools of [`assistant`](crate::assistant) take about 28,000 tokens, and the recipe of a part
//! is a tree. A small model needs minutes to read that, and loses count of the brackets. So it gets
//! few tools with short descriptions, and a part is a list of flat steps. They only write the same
//! requests in another way: [`Workbench`] makes an ordinary request of an operation from each one,
//! so there is nothing here that other clients cannot do.
//!
//! Such a model knows which pieces a chair has, but not how to calculate where they are. So it says
//! on which piece another one stands and at which side, and the coordinates are calculated here. It
//! also has to list the pieces before it writes the steps, or it forgets most of them.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use slicerin_engine::{
    CreateObject, EditObject, Operation, Recipe, RecipeResponse, Side, SplitObject,
};

use crate::assistant::{self, Tool};

/// What the model should know. It takes the place of the guide of `engine`.
pub const GUIDE: &str = "\
You make 3D models and prepare them for printing with the tools of Slicerin, while the user watches \
the document. Lengths are in millimetres. X is to the right (width), Y to the back (depth) and Z up \
(height).
Use a tool for everything that the user asks to make, change or look at. Never say that something is \
done before a tool did it.
If the document has an object and the user speaks of it (the object, the model, the part, its faces), change \
that object and make no new one. Its number is at the end of the message of the user. Choose the tool:
- add or extrude something on its faces, or cut a pocket or a hole into a face: `extrude`. The side \
faces are front, back, left and right, not top or bottom: for all of them, call it once with \"all_sides\". A cube of 10 mm on \
each side face of object 1 is {\"object\": 1, \"face\": \"all_sides\", \"shape\": \"box\", \"width\": 10, \"height\": 10, \
\"length\": 10, \"action\": \"add\"}, and a hole of 4 mm, 7 mm deep, in its front is {\"object\": 1, \"face\": \"front\", \
\"shape\": \"cylinder\", \"diameter\": 4, \"length\": 7, \"action\": \"cut\"}.
- cut it into pieces, divide it: `split_object`. Horizontal slices follow each other along z, and pieces from left to \
right along x: {\"object\": 1, \"axis\": \"x\", \"pieces\": 5}.
- make it higher, longer, thicker or shorter at one face: `move_face`.
- make its surface smooth: `smooth_object`.
- change the pieces of a part that you made: `edit_object`.
- find out whether it can be printed: `check_object`.
To make something new, use `create_object` at once, with all its pieces from the ground up: one \
step for each piece or hole. Say with \"on\" which piece is below it and with \"place\" where it \
stands; the position is calculated from that. Choose the sizes yourself if the user does not say \
them, up to about 100 mm: make large things as small models.
For example, a bench is {\"name\": \"bench\", \"pieces\": \"4 legs on the ground at the corners, seat on \
the legs, back on the seat at the back\", \"steps\": [{\"name\": \"legs\", \"shape\": \"box\", \"on\": \"ground\", \
\"place\": \"corners\", \"width\": 6, \"depth\": 6, \"height\": 30}, {\"name\": \"seat\", \"shape\": \"box\", \"on\": \
\"legs\", \"place\": \"middle\", \"width\": 90, \"depth\": 35, \"height\": 5}, {\"name\": \"back\", \"shape\": \"box\", \
\"on\": \"seat\", \"place\": \"back\", \"width\": 90, \"depth\": 5, \"height\": 35}]}. A flat plate with a \
hole has the pieces \"plate on the ground, 1 hole in the plate in the middle\" and the steps {\"name\": \"plate\", \
\"shape\": \"box\", \"on\": \"ground\", \"place\": \"middle\", \"width\": 50, \"depth\": 30, \"height\": 4} and \
{\"name\": \"hole\", \"shape\": \"hole\", \"on\": \"plate\", \"place\": \"middle\", \"diameter\": 8, \"height\": 0}. Write \
numbers, never names or calculations.
To change a part, use `edit_object` with only the steps that change. The others move with them. If no tool can do what the user wants, say so and change nothing. \
The message of the user has the numbers of the objects.
`adjust_settings` changes the print, for example {\"process\": {\"layer_height_mm\": 0.2, \"walls\": 3, \
\"infill_density\": 0.2, \"supports\": true, \"brim_width_mm\": 5}}.
If a tool fails, read the reason and change the request. Never send the same request again. You cannot see pictures or \
save files.
Answer in one or two short sentences, in plain text and in the language of the user.";

/// What the model hears if the server could not read its request for a tool.
pub const ASK_AGAIN: &str =
    "Your request for a tool could not be read, so nothing was done. Write it again.";

/// What the model hears if its request was not JSON.
const NOT_JSON: &str = "the request is not valid JSON. Write each value as a number, such as 40, not \
                        as a name or a calculation";

/// Operations that the model gets as they are.
const AS_THEY_ARE: [&str; 9] = [
    "split_object",
    "combine_objects",
    "copy_object",
    "remove_object",
    "lay_object",
    "undo_change",
    "adjust_settings",
    "check_object",
    assistant::SLICE,
];

/// The tool that makes a surface smooth, and the step of the recipe that does it.
const SMOOTH: &str = "smooth_object";
const SMOOTH_STEP: &str = "smooth";

/// The tool that moves a whole face, and how the names of its steps start.
const MOVE: &str = "move_face";
const MOVE_STEP: &str = "move ";

/// The tool that puts a shape on faces, or cuts it into them.
const EXTRUDE: &str = "extrude";

/// Half the height of a hole without one, in mm. It goes through every part that can be printed.
const THROUGH: f64 = 1000.0;

/// The tools, always in the same order.
pub fn tools() -> Vec<Tool> {
    let all = assistant::tools();
    let chosen = AS_THEY_ARE.iter().filter_map(|name| {
        let mut tool = all.iter().find(|tool| tool.name == *name)?.clone();
        if let Some(schema) = tool.request.as_object_mut() {
            // It says the same as the description of the tool.
            schema.remove("description");
        }
        shorten(&mut tool.request);
        // A small model leaves out what it may, also if the user said it.
        if *name == SplitObject::NAME {
            tool.request["required"] = json!(["object", "axis", "pieces"]);
        }
        Some(tool)
    });
    let chosen: Vec<_> = chosen.collect();
    let mut tools = Vec::new();
    // The first ones are chosen more often.
    tools.push(Tool {
        name: EXTRUDE,
        description: "Extrudes a box or a cylinder from the middle of a face of an object, or cuts \
                      it into the face. Works with every object, also with one of a file.",
        request: json!({
            "type": "object",
            "properties": {
                "object": { "type": "integer", "description": "Number of the object." },
                "face": {
                    "type": "string",
                    "enum": ["all_sides", "front", "back", "left", "right", "top", "bottom"],
                    "description": "all_sides are the four side faces, with one on each.",
                },
                "shape": { "type": "string", "enum": ["box", "cylinder"] },
                "diameter": { "type": "number", "description": "Only of a cylinder or a round hole, in mm." },
                "width": { "type": "number", "description": "Only of a box: size along the face, in mm." },
                "height": { "type": "number", "description": "Only of a box: size upwards on the face, in mm." },
                "length": {
                    "type": "number",
                    "description": "How far it sticks out of the face, or the depth of a cut, in mm. 0 \
                                    cuts through the whole object.",
                },
                "action": { "type": "string", "enum": ["add", "cut"] },
            },
            "required": ["object", "face", "shape", "length", "action"],
        }),
        is_read_only: false,
    });
    tools.push(Tool {
        name: SMOOTH,
        description: "Makes the rough surface of a part smooth, for example one from photos or a \
                      scan.",
        request: json!({
            "type": "object",
            "properties": {
                "object": { "type": "integer", "description": "Number of the object." },
                "size": {
                    "type": "number",
                    "description": "Bumps narrower than this disappear, in mm. 3 is usual, 5 is \
                                    a lot.",
                },
            },
            "required": ["object", "size"],
        }),
        is_read_only: false,
    });
    tools.push(Tool {
        name: MOVE,
        description: "Moves a whole flat face of an object: makes the object higher, longer, thicker \
                      or shorter there.",
        request: json!({
            "type": "object",
            "properties": {
                "object": { "type": "integer", "description": "Number of the object." },
                "face": { "type": "string", "enum": ["front", "back", "left", "right", "top", "bottom"] },
                "distance": {
                    "type": "number",
                    "description": "In mm: positive to grow, negative to shrink.",
                },
            },
            "required": ["object", "face", "distance"],
        }),
        is_read_only: false,
    });
    tools.push(Tool {
        name: EditObject::NAME,
        description: "Changes a part or adds pieces and holes to it, also to one of a file. A step \
                      with the name of an old one replaces it, and one with another name is new.",
        request: json!({
            "type": "object",
            "properties": {
                "object": { "type": "integer", "description": "Number of the object." },
                "steps": {
                    "type": "array",
                    "items": { "type": "object" },
                    "description": "The steps that change or are new, with the same fields as in \
                                    create_object.",
                },
                "remove_steps": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Names of steps to take away.",
                },
            },
            "required": ["object"],
        }),
        is_read_only: false,
    });
    tools.push(Tool {
        name: CreateObject::NAME,
        description: "Makes a new part from simple shapes.",
        request: json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "description": "Name of the part." },
                // It is only there so that the model thinks before it writes the steps.
                "pieces": {
                    "type": "string",
                    "description": "All pieces and holes that such an object has in reality, from \
                                    the ground up, and on what each one stands.",
                },
                "steps": steps(),
            },
            "required": ["name", "pieces", "steps"],
        }),
        is_read_only: false,
    });
    tools.extend(chosen);
    tools
}

/// Leaves out what does not help to write a request, and writes each definition where it is used.
fn shorten(schema: &mut Value) {
    let definitions = schema
        .as_object_mut()
        .and_then(|fields| fields.remove("$defs"));
    clean(schema, &definitions.unwrap_or_default(), 0);
}

fn clean(schema: &mut Value, definitions: &Value, depth: usize) {
    /// Definitions that contain themselves end here.
    const DEEPEST: usize = 20;
    if depth > DEEPEST {
        return;
    }
    if let Some(fields) = schema.as_object_mut() {
        if let Some(reference) = fields.remove("$ref") {
            let name = reference.as_str().and_then(|path| path.rsplit('/').next());
            let definition = definitions[name.unwrap_or_default()].as_object();
            for (name, value) in definition.into_iter().flatten() {
                // The description of the field says more than that of its type.
                fields.entry(name.clone()).or_insert_with(|| value.clone());
            }
        }
        // A choice between names.
        let choices = fields.get("oneOf").and_then(Value::as_array);
        let names = choices.and_then(|all| {
            let names = all.iter().map(|choice| choice.get("const").cloned());
            names.collect::<Option<Vec<_>>>()
        });
        if let Some(names) = names {
            fields.remove("oneOf");
            fields.insert("enum".to_owned(), json!(names));
        }
        for name in ["$schema", "additionalProperties", "minimum", "maximum"] {
            fields.remove(name);
        }
        // The name of a field may be one of these, but then it is not a text.
        for name in ["format", "title"] {
            if fields.get(name).is_some_and(Value::is_string) {
                fields.remove(name);
            }
        }
    }
    match schema {
        Value::Object(fields) => {
            let all = fields.values_mut();
            all.for_each(|value| clean(value, definitions, depth + 1));
        }
        Value::Array(values) => {
            let all = values.iter_mut();
            all.for_each(|value| clean(value, definitions, depth + 1));
        }
        _ => {}
    }
}

/// The schema of a list of [`Step`]s.
fn steps() -> Value {
    let number = |description: &str| json!({ "type": "number", "description": description });
    json!({
        "type": "array",
        "description": "One for every piece and hole, from the ground up.",
        "items": {
            "type": "object",
            "properties": {
                "name": { "type": "string", "description": "Name of the piece, such as legs." },
                "shape": {
                    "type": "string",
                    "enum": ["box", "cylinder", "cone", "sphere", "hole"],
                    "description": "A hole is round and removes material.",
                },
                "on": {
                    "type": "string",
                    "description": "Name of the piece below it, or ground, or object for the whole \
                                    part. For a hole, the piece that gets it.",
                },
                "place": {
                    "type": "string",
                    "enum": [
                        "middle", "back", "front", "left", "right", "corners", "left_and_right",
                        "front_and_back",
                    ],
                    "description": "Where it is, seen from above. corners makes 4 of them, such as \
                                    four legs or wheels; left_and_right and front_and_back make 2.",
                },
                "width": number("Size of a box along X, in mm."),
                "depth": number("Size of a box along Y, in mm."),
                "height": number("Size along Z, in mm. 0 for a hole through the whole part."),
                "diameter": number("Of a hole, cylinder or sphere, or of a cone at the bottom."),
                "top_diameter": number("Of a cone at the top."),
                "x": number("Moves it to the right, in mm."),
                "y": number("Moves it to the back, in mm."),
                "action": {
                    "type": "string",
                    "enum": ["add", "remove"],
                    "description": "remove cuts the shape out of the top. By default add.",
                },
            },
            // A small model forgets what it may leave out.
            "required": ["name", "shape", "on", "place", "height"],
        },
    })
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    name: String,
    #[serde(default, rename = "pieces")]
    _pieces: Value,
    steps: Vec<Map<String, Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Extrude {
    object: u32,
    face: String,
    shape: String,
    #[serde(default)]
    diameter: f64,
    #[serde(default)]
    width: f64,
    #[serde(default)]
    height: f64,
    length: f64,
    action: Cutting,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Cutting {
    Add,
    #[serde(alias = "remove")]
    Cut,
}

impl Extrude {
    /// The same as a step, with a name that is free.
    fn step(self, current: Option<&RecipeResponse>) -> Map<String, Value> {
        let is_taken = |name: &str| {
            current.is_some_and(|current| current.recipe.steps.iter().any(|step| step.name == name))
        };
        let face = self.face.trim_end_matches("_side");
        let base = format!("{} {}", self.shape, face.replace('_', " "));
        let names = std::iter::once(base.clone()).chain((2..).map(|n| format!("{base} {n}")));
        let name = names.into_iter().find(|name| !is_taken(name));
        let place = if face == "all_sides" {
            face.to_owned()
        } else {
            format!("{face}_side")
        };
        let action = if self.action == Cutting::Cut {
            "remove"
        } else {
            "add"
        };
        let mut step = json!({
            "name": name, "shape": self.shape, "on": "object", "place": place, "action": action,
        });
        if self.shape == "box" {
            // With one size, it is a square on the face, and with only the length a cube.
            let sizes = [self.width, self.height, self.length];
            let known = |first: f64| if first == 0.0 { None } else { Some(first) };
            let width = known(sizes[0]).or(known(sizes[1])).or(known(sizes[2]));
            let height = known(sizes[1]).or(width);
            // Nothing can be added with no length: it means a cube.
            let is_flat = self.length == 0.0 && self.action == Cutting::Add;
            step["width"] = json!(width);
            step["height"] = json!(height);
            step["depth"] = json!(width.filter(|_| is_flat).unwrap_or(self.length));
        } else {
            step["diameter"] = json!(if self.diameter == 0.0 {
                self.width
            } else {
                self.diameter
            });
            step["height"] = json!(self.length);
        }
        match step {
            Value::Object(step) => step,
            _ => Map::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveFace {
    object: u32,
    face: Side,
    distance: f64,
}

impl MoveFace {
    /// The same as a step, with a name that is free.
    fn step(&self, current: Option<&RecipeResponse>) -> Value {
        let is_taken = |name: &String| {
            current
                .is_some_and(|current| current.recipe.steps.iter().any(|step| step.name == *name))
        };
        let side = format!("{:?}", self.face).to_lowercase();
        let first = format!("{MOVE_STEP}{side}");
        let names = std::iter::once(first.clone()).chain((2..).map(|n| format!("{first} {n}")));
        let name = names.into_iter().find(|name| !is_taken(name));
        let placement = current.map(|current| current.placement);
        let towards = self.face.towards(&placement.unwrap_or_default());
        let action = json!({ "move_face": { "towards": towards, "outermost": true, "distance_mm": self.distance } });
        json!({ "name": name, "do": action })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Smooth {
    object: u32,
    #[serde(default = "usual_size")]
    size: f64,
}

/// The size of the bumps that disappear if the model gives none, in mm.
fn usual_size() -> f64 {
    3.0
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    object: u32,
    #[serde(default)]
    steps: Vec<Map<String, Value>>,
    #[serde(default)]
    remove_steps: Vec<String>,
}

/// A step of a recipe without anything inside it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    name: String,
    action: Option<Action>,
    shape: Shape,
    on: Option<String>,
    #[serde(default)]
    place: Place,
    width: Option<f64>,
    depth: Option<f64>,
    height: Option<f64>,
    diameter: Option<f64>,
    top_diameter: Option<f64>,
    #[serde(default)]
    x: f64,
    #[serde(default)]
    y: f64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    Add,
    Remove,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Shape {
    Box,
    Cylinder,
    Cone,
    Sphere,
    Hole,
}

/// Where a piece is on the part, seen from above.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Place {
    #[default]
    #[serde(alias = "center", alias = "centre")]
    Middle,
    Back,
    Front,
    Left,
    Right,
    Corners,
    LeftAndRight,
    FrontAndBack,
    FrontSide,
    BackSide,
    LeftSide,
    RightSide,
    AllSides,
    TopSide,
    BottomSide,
}

impl Place {
    /// The faces that it means.
    fn faces(self) -> &'static [Side] {
        match self {
            Self::FrontSide => &[Side::Front],
            Self::BackSide => &[Side::Back],
            Self::LeftSide => &[Side::Left],
            Self::RightSide => &[Side::Right],
            Self::TopSide => &[Side::Top],
            Self::BottomSide => &[Side::Bottom],
            Self::AllSides => &[Side::Front, Side::Back, Side::Left, Side::Right],
            _ => &[],
        }
    }

    /// The side along X and Y, and whether there is one more on the other side of each.
    fn sides(self) -> ([f64; 2], [bool; 2]) {
        match self {
            Self::Middle
            | Self::FrontSide
            | Self::BackSide
            | Self::LeftSide
            | Self::RightSide
            | Self::AllSides
            | Self::TopSide
            | Self::BottomSide => ([0.0, 0.0], [false, false]),
            Self::Back => ([0.0, 1.0], [false, false]),
            Self::Front => ([0.0, -1.0], [false, false]),
            Self::Left => ([-1.0, 0.0], [false, false]),
            Self::Right => ([1.0, 0.0], [false, false]),
            Self::Corners => ([1.0, 1.0], [true, true]),
            Self::LeftAndRight => ([1.0, 0.0], [true, false]),
            Self::FrontAndBack => ([0.0, 1.0], [false, true]),
        }
    }
}

/// What the user said, and which objects there are.
pub fn with_objects(text: &str, objects: &[(u32, &str)]) -> String {
    let objects = objects.iter();
    let objects = objects.map(|(number, name)| format!("{number} is “{name}”"));
    let objects = objects.collect::<Vec<_>>().join(", ");
    let objects = if objects.is_empty() { "none" } else { &objects };
    format!("{text}\n\n(Objects in the document: {objects}.)")
}

/// Makes ordinary requests from those of the model, and remembers the steps of each part. A change
/// of one step may move the others, and the recipe does not tell which piece stands on which.
#[derive(Debug, Default)]
pub struct Workbench {
    /// The steps of all parts as they were at some time, and the recipe that they became. The
    /// document decides which of them is valid, because the user may undo or change things.
    versions: Vec<(Vec<Map<String, Value>>, Recipe)>,
}

impl Workbench {
    /// The request of the operation with this name, from what the model wrote. `recipe_of` tells how
    /// an object of the document is made. An error tells the model what to correct.
    pub fn translate(
        &mut self,
        name: &str,
        request: Value,
        recipe_of: &mut dyn FnMut(u32) -> Option<RecipeResponse>,
    ) -> Result<(String, Value), String> {
        // So the server marks what was not JSON.
        if request.get("INVALID_JSON").is_some() {
            return Err(NOT_JSON.to_owned());
        }
        let request = if name == CreateObject::NAME {
            let create: Create = serde_json::from_value(request).map_err(wrong)?;
            let steps = recipe(&create.steps, None)?;
            let request = json!({ "name": create.name, "recipe": { "steps": steps } });
            self.remember(create.steps, &request["recipe"])?;
            request
        } else if name == EditObject::NAME {
            let edit: Edit = serde_json::from_value(request).map_err(wrong)?;
            self.edit(edit, recipe_of)?
        } else if name == EXTRUDE {
            let extrude: Extrude = serde_json::from_value(request).map_err(wrong)?;
            let object = extrude.object;
            let edit = Edit {
                object,
                steps: vec![extrude.step(recipe_of(object).as_ref())],
                remove_steps: Vec::new(),
            };
            let request = self.edit(edit, recipe_of)?;
            return Ok((EditObject::NAME.to_owned(), request));
        } else if name == SMOOTH {
            let Smooth { object, size } = serde_json::from_value(request).map_err(wrong)?;
            let step = json!({ "name": SMOOTH_STEP, "do": { "smooth": { "size_mm": size } } });
            return self.finish(object, &step, recipe_of(object).as_ref());
        } else if name == MOVE {
            let request: MoveFace = serde_json::from_value(request).map_err(wrong)?;
            let current = recipe_of(request.object);
            return self.finish(
                request.object,
                &request.step(current.as_ref()),
                current.as_ref(),
            );
        } else if AS_THEY_ARE.contains(&name) {
            request
        } else {
            return Err("there is no such tool".to_owned());
        };
        Ok((name.to_owned(), request))
    }

    /// Adds a step that changes the whole part, after its pieces.
    fn finish(
        &mut self,
        object: u32,
        step: &Value,
        current: Option<&RecipeResponse>,
    ) -> Result<(String, Value), String> {
        if let Some(current) = current
            && let Some(steps) = self.steps_of(&current.recipe)
        {
            let after = changed(&current.recipe, std::slice::from_ref(step), &[])?;
            self.remember(steps, &after)?;
        }
        let request = json!({ "object": object, "steps": [{ "put": { "step": step } }] });
        Ok((EditObject::NAME.to_owned(), request))
    }

    fn edit(
        &mut self,
        edit: Edit,
        recipe_of: &mut dyn FnMut(u32) -> Option<RecipeResponse>,
    ) -> Result<Value, String> {
        if edit.steps.is_empty() && edit.remove_steps.is_empty() {
            return Err("the request changes nothing: write the steps that change".to_owned());
        }
        let current = recipe_of(edit.object).ok_or("there is no object with this number")?;
        let mut all = self.steps_of(&current.recipe).unwrap_or_default();
        // What was made in another way, such as an object of a file, is one piece below the others.
        let is_known = |name: &str| {
            all.iter()
                .any(|step| step.get("name") == Some(&json!(name)))
        };
        let others = current.recipe.steps.iter().map(|step| step.name.as_str());
        let others = others.filter(|name| !is_finish(name) && !is_known(name));
        let base = others.count() > 0;
        all.retain(|step| {
            let is_removed = |name: &String| step.get("name") == Some(&json!(name));
            !edit.remove_steps.iter().any(is_removed)
        });
        for (index, step) in edit.steps.iter().enumerate() {
            let mut others = edit.steps[..index].iter();
            if others.any(|other| other.get("name") == step.get("name")) {
                return Err("two steps have the same name: give each one its own".to_owned());
            }
        }
        for step in edit.steps {
            let mut same = all.iter_mut();
            match same.find(|old| old.get("name") == step.get("name")) {
                // What it does not say stays as it was.
                Some(old) => old.extend(step),
                None => all.push(step),
            }
        }
        let steps = recipe(&all, base.then_some(&current))?;
        let after = changed(&current.recipe, &steps, &edit.remove_steps)?;
        let put = steps.iter().map(|step| json!({ "put": { "step": step } }));
        let delete = edit.remove_steps.iter();
        let delete = delete.map(|name| json!({ "delete": { "name": name } }));
        let changes: Vec<_> = put.chain(delete).collect();
        self.remember(all, &after)?;
        Ok(json!({ "object": edit.object, "steps": changes }))
    }

    /// The flat steps that became a recipe.
    fn steps_of(&self, recipe: &Recipe) -> Option<Vec<Map<String, Value>>> {
        let mut versions = self.versions.iter().rev();
        let version = versions.find(|(_, made)| made == recipe);
        version.map(|(steps, _)| steps.clone())
    }

    fn remember(&mut self, steps: Vec<Map<String, Value>>, recipe: &Value) -> Result<(), String> {
        let recipe = serde_json::from_value(recipe.clone()).map_err(wrong)?;
        self.versions.push((steps, recipe));
        Ok(())
    }
}

/// A recipe as it is after a change of some steps, in the same way as `edit_object` does it.
fn changed(recipe: &Recipe, put: &[Value], deleted: &[String]) -> Result<Value, String> {
    let mut recipe = serde_json::to_value(recipe).map_err(wrong)?;
    if let Some(steps) = recipe["steps"].as_array_mut() {
        for step in put {
            match steps.iter_mut().find(|old| old["name"] == step["name"]) {
                Some(old) => *old = step.clone(),
                None => steps.push(step.clone()),
            }
        }
        steps.retain(|step| !deleted.iter().any(|name| step["name"] == *name));
    }
    Ok(recipe)
}

fn wrong(error: serde_json::Error) -> String {
    format!("the request is not valid: {error}")
}

/// Whether a step changes the whole part and is not one of its pieces.
fn is_finish(name: &str) -> bool {
    name == SMOOTH_STEP || name.starts_with(MOVE_STEP)
}

/// Whether a tool makes something from steps. The same request twice is never what the user wants.
pub fn is_making(name: &str) -> bool {
    [CreateObject::NAME, EditObject::NAME, SMOOTH, EXTRUDE, MOVE].contains(&name)
}

/// What the model has to know of an answer. After a part was made, that is its size and which steps
/// are in a wrong place, because a small model does not find that in the numbers.
pub fn shorten_answer(name: &str, answer: Value) -> Value {
    if !is_making(name) {
        return answer;
    }
    let change = |step: &Value| step["volume_change_mm3"].as_f64().unwrap_or(0.0);
    let steps = answer["steps"].as_array().map_or(&[][..], Vec::as_slice);
    let idle = steps.iter().filter(|step| change(step).abs() < 1e-6);
    let mut problems: Vec<_> = idle
        .map(|step| {
            let name = step["name"].as_str().unwrap_or_default();
            format!(
                "The step “{name}” changed nothing, because it lies inside another one or cuts \
                 only air. Change its “on”, “place” or size."
            )
        })
        .collect();
    let measured = &answer["measurements"];
    let pieces = measured["shells"].as_u64().unwrap_or(1);
    // A cavity counts as one too.
    if pieces > 1 && steps.iter().all(|step| change(step) >= 0.0) {
        problems.push(format!(
            "The part is in {pieces} pieces that do not touch. Change “on”, “place” or a size so \
             that they touch."
        ));
    }
    let size = measured["size_mm"].as_array().into_iter().flatten();
    let size = size.filter_map(Value::as_f64);
    let size: Vec<_> = size.map(|size| (size * 100.0).round() / 100.0).collect();
    let mut short = json!({ "object": answer["object"], "size_mm": size });
    if !problems.is_empty() {
        short["problems"] = json!(problems);
    }
    short
}

/// The steps of a recipe, with the place of each piece. `base` is an object that they change, if it
/// was not made with such steps.
fn recipe(
    steps: &[Map<String, Value>],
    base: Option<&RecipeResponse>,
) -> Result<Vec<Value>, String> {
    let read = |step: &Map<String, Value>| {
        serde_json::from_value::<Step>(step.clone().into()).map_err(wrong)
    };
    let steps = steps.iter().map(read).collect::<Result<Vec<_>, _>>()?;
    // The sides are those of the widest piece: the legs of a table are below the corners of its top.
    let mut part = [0.0, 0.0];
    let mut center = [0.0, 0.0];
    if let Some(RecipeResponse { min_mm, max_mm, .. }) = base {
        part = [0, 1].map(|axis| max_mm[axis] - min_mm[axis]);
        center = [0, 1].map(|axis| (max_mm[axis] + min_mm[axis]) / 2.0);
    }
    let pieces = steps.iter().filter(|step| !step.is_removed());
    for step in pieces.filter(|step| base.is_none() && step.place.faces().is_empty()) {
        let [width, depth] = step.area()?;
        if width * depth > part[0] * part[1] {
            part = [width, depth];
            center = [step.x, step.y];
        }
    }
    let make = |step: &Step| {
        if step.place.faces().is_empty() {
            step.recipe(&steps, part, center, base)
        } else {
            step.on_side(&steps, part, center, base)
        }
    };
    steps.iter().map(make).collect()
}

impl Step {
    fn is_removed(&self) -> bool {
        matches!(
            (self.shape, self.action),
            (Shape::Hole, _) | (_, Some(Action::Remove))
        )
    }

    fn need(&self, value: Option<f64>, what: &str) -> Result<f64, String> {
        // Zero means the same as nothing.
        let value = value.filter(|value| *value != 0.0);
        value.ok_or_else(|| {
            format!(
                "the step “{}” needs a {what}: write \"{what}\" in it, in mm",
                self.name
            )
        })
    }

    /// Its size along X and Y.
    fn area(&self) -> Result<[f64; 2], String> {
        if let Shape::Box = self.shape {
            return Ok([
                self.need(self.width, "width")?,
                self.need(self.depth, "depth")?,
            ]);
        }
        let diameter = self.need(self.diameter.or(self.width), "diameter")?;
        Ok([diameter; 2])
    }

    /// The height at which it ends. `most` is how many pieces may be below it.
    fn top(
        &self,
        steps: &[Self],
        most: usize,
        base: Option<&RecipeResponse>,
    ) -> Result<f64, String> {
        let height = match self.shape {
            Shape::Sphere => self.area()?[0],
            _ => self.need(self.height, "height")?,
        };
        Ok(self.bottom(steps, most, base)? + height)
    }

    /// The height of the piece that it stands on.
    fn bottom(
        &self,
        steps: &[Self],
        most: usize,
        base: Option<&RecipeResponse>,
    ) -> Result<f64, String> {
        let on = self.on.as_deref().unwrap_or_default().trim();
        if ["", "ground"].contains(&on) || on == self.name {
            return Ok(base.map_or(0.0, |base| base.min_mm[2]));
        }
        let mut pieces = steps.iter().filter(|step| !step.is_removed());
        let below = pieces.find(|step| step.name == on);
        if let (None, Some(base)) = (below, base) {
            return Ok(base.max_mm[2]);
        }
        let below = below.ok_or_else(|| {
            let names = steps.iter().filter(|step| !step.is_removed());
            let names: Vec<_> = names.map(|step| step.name.as_str()).collect();
            format!(
                "the step “{}” is on “{on}”, but there is no such piece. There are: ground, {}",
                self.name,
                names.join(", ")
            )
        })?;
        let most = most.checked_sub(1).ok_or_else(|| {
            let name = &self.name;
            format!("the step “{name}” stands on itself, because the pieces below it are on it")
        })?;
        below.top(steps, most, base)
    }

    /// The step as a recipe has it, on a part of this size along X and Y.
    fn recipe(
        &self,
        steps: &[Self],
        part: [f64; 2],
        center: [f64; 2],
        base: Option<&RecipeResponse>,
    ) -> Result<Value, String> {
        let is_removed = self.is_removed();
        let area = self.area()?;
        let bottom = self.bottom(steps, steps.len(), base)?;
        let (height, z) = match self.height.filter(|height| *height != 0.0) {
            _ if matches!(self.shape, Shape::Sphere) => {
                // Its middle is at its origin. One that is removed is a hollow in the top.
                let radius = area[0] / 2.0;
                (0.0, if is_removed { bottom } else { bottom + radius })
            }
            // From the top of the piece downwards, and a little above it.
            Some(height) if is_removed => (height + 1.0, bottom - height),
            None if is_removed => (2.0 * THROUGH, -THROUGH),
            height => (self.need(height, "height")?, bottom),
        };
        let shape = self.solid(area, height);
        let (sides, copies) = self.place.sides();
        let moved = [self.x, self.y];
        let mut at = [0.0, 0.0, z];
        let mut repeat = Vec::new();
        for axis in 0..2 {
            // A hole keeps its own size away from the edge.
            let edge = if is_removed { 1.5 } else { 0.5 } * area[axis];
            let side = (part[axis] / 2.0 - edge).max(0.0) * sides[axis] + moved[axis];
            // The widest piece itself is already where it was moved to.
            let is_widest = base.is_none() && !is_removed && area == part && moved == center;
            at[axis] = side + if is_widest { 0.0 } else { center[axis] };
            if copies[axis] && side != 0.0 {
                let mut normal = [0, 0, 0];
                normal[axis] = 1;
                let mut middle = [0.0; 3];
                middle[axis] = center[axis];
                let mirror = json!({ "normal": normal, "center_mm": middle });
                repeat.push(json!({ "mirror": mirror }));
            }
        }
        let action = if is_removed { "remove" } else { "add" };
        let body = json!({ "shape": shape, "at_mm": at, "repeat": repeat });
        Ok(json!({ "name": self.name, "do": { action: body } }))
    }

    /// The step on faces. The engine finds their middle, also on rough ones.
    fn on_side(
        &self,
        steps: &[Self],
        part: [f64; 2],
        center: [f64; 2],
        base: Option<&RecipeResponse>,
    ) -> Result<Value, String> {
        let is_removed = self.is_removed();
        // How far it sticks out, or how deep it goes.
        let long = match self.shape {
            Shape::Box => self.depth,
            _ => self.height,
        };
        let long = long.filter(|long| *long != 0.0);
        let (long, start) = match long {
            Some(long) if is_removed => (long + 1.0, -long),
            None if is_removed => (2.0 * THROUGH, -THROUGH),
            long => {
                let name = match self.shape {
                    Shape::Box => "depth",
                    _ => "height",
                };
                let radius = || self.area().map(|area| area[0]);
                let long = match self.shape {
                    Shape::Sphere => radius()?,
                    _ => self.need(long, name)?,
                };
                (long, 0.0)
            }
        };
        let shape = if let Shape::Box = self.shape {
            let size = [
                self.need(self.width, "width")?,
                self.need(self.height, "height")?,
                long,
            ];
            json!({ "box": { "size_mm": size } })
        } else {
            self.solid(self.area()?, long)
        };
        let start = match self.shape {
            Shape::Sphere if is_removed => 0.0,
            Shape::Sphere => long / 2.0,
            _ => start,
        };
        // The faces of one piece, if its place is known.
        let on = self.on.as_deref().unwrap_or_default().trim();
        let mut pieces = steps.iter().filter(|step| step.name == on);
        let piece = pieces.find(|step| !step.is_removed() && step.place.faces().is_empty());
        let mut within = Value::Null;
        if let Some(piece) = piece {
            let made = piece.recipe(steps, part, center, base)?;
            let body = &made["do"]["add"];
            if body["repeat"].as_array().is_some_and(Vec::is_empty) {
                let at = |axis: usize| body["at_mm"][axis].as_f64().unwrap_or_default();
                let half = piece.area()?.map(|size| size / 2.0 + 1.0);
                let bottom = piece.bottom(steps, steps.len(), base)?;
                let top = piece.top(steps, steps.len(), base)?;
                within = json!({
                    "from_mm": [at(0) - half[0], at(1) - half[1], bottom],
                    "to_mm": [at(0) + half[0], at(1) + half[1], top],
                });
            }
        }
        let placement = base.map(|base| base.placement).unwrap_or_default();
        let faces = self.place.faces().iter().map(|side| {
            let mut face = json!({ "towards": side.towards(&placement) });
            if !within.is_null() {
                face["within"] = within.clone();
            }
            face
        });
        let faces: Vec<_> = faces.collect();
        let action = if is_removed { "remove" } else { "add" };
        let body = json!({ "shape": shape, "at_mm": [self.x, self.y, start], "on": faces });
        Ok(json!({ "name": self.name, "do": { action: body } }))
    }

    /// The shape, with its size along X and Y.
    fn solid(&self, area: [f64; 2], height: f64) -> Value {
        let radius = area[0] / 2.0;
        match self.shape {
            Shape::Box => json!({ "box": { "size_mm": [area[0], area[1], height] } }),
            Shape::Cylinder | Shape::Hole => {
                json!({ "cylinder": { "radius_mm": radius, "height_mm": height } })
            }
            Shape::Cone => json!({ "cone": {
                "bottom_radius_mm": radius,
                "top_radius_mm": self.top_diameter.unwrap_or(0.0) / 2.0,
                "height_mm": height,
            } }),
            Shape::Sphere => json!({ "sphere": { "radius_mm": radius } }),
        }
    }
}

#[cfg(test)]
mod tests {
    use slicerin_engine::{GetRecipe, ImportModel, ObjectId, Session};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    /// A document and what is remembered of its parts.
    #[derive(Default)]
    struct Shop {
        session: Session,
        bench: Workbench,
    }

    impl Shop {
        fn call(&mut self, name: &str, request: Value) -> Result<Value, String> {
            let session = &mut self.session;
            let mut recipe_of = |object: u32| {
                let object = ObjectId(object);
                session.run(&GetRecipe { object }, &()).ok()
            };
            let (name, request) = self.bench.translate(name, request, &mut recipe_of)?;
            let answer = session.call(&name, request, &());
            answer.map_err(|error| error.to_string())
        }

        fn make(&mut self, steps: Value) -> Value {
            let request = json!({ "name": "a", "pieces": "", "steps": steps });
            self.call("create_object", request).unwrap()
        }
    }

    fn chair() -> Value {
        json!([
            { "name": "legs", "shape": "box", "on": "ground", "place": "corners", "width": 5,
              "depth": 5, "height": 40 },
            { "name": "seat", "shape": "box", "on": "legs", "place": "middle", "width": 45,
              "depth": 40, "height": 4 },
            { "name": "back", "shape": "box", "on": "seat", "place": "back", "width": 45,
              "depth": 3, "height": 40 },
        ])
    }

    fn close(value: &Value, expected: &[f64]) {
        let values = value.as_array().unwrap().iter();
        let values: Vec<_> = values.map(|value| value.as_f64().unwrap()).collect();
        let is_close = |(a, b): (&f64, &f64)| (a - b).abs() < 1e-6;
        assert!(values.iter().zip(expected).all(is_close), "{values:?}");
    }

    #[test]
    fn the_pieces_of_a_chair_stand_on_each_other() {
        let mut shop = Shop::default();
        let made = shop.make(chair());
        close(&made["measurements"]["size_mm"], &[45.0, 40.0, 84.0]);
        let volume = made["measurements"]["volume_mm3"].as_f64().unwrap();
        let expected = 4.0 * 1000.0 + 45.0 * 40.0 * 4.0 + 45.0 * 3.0 * 40.0;
        assert!((volume - expected).abs() < 1e-3, "{volume}");
        assert_eq!(made["measurements"]["shells"], 1);
        let short = shorten_answer("create_object", made);
        assert_eq!(short, json!({ "object": 1, "size_mm": [45.0, 40.0, 84.0] }));
    }

    #[test]
    fn a_change_moves_the_other_pieces_also_after_undoing() {
        let mut shop = Shop::default();
        shop.make(chair());
        let wide = json!({ "object": 1, "steps": [{ "name": "seat", "width": 60 }] });
        let changed = shop.call("edit_object", wide).unwrap();
        close(&changed["measurements"]["size_mm"], &[60.0, 40.0, 84.0]);
        let recipe = shop.session.call("get_recipe", json!({ "object": 1 }), &());
        let legs = &recipe.unwrap()["recipe"]["steps"][0]["do"]["add"]["at_mm"];
        close(legs, &[27.5, 17.5, 0.0]);

        shop.session.call("undo_change", json!({}), &()).unwrap();
        let high = json!({ "object": 1, "steps": [{ "name": "legs", "height": 50 }],
            "remove_steps": ["back"] });
        let changed = shop.call("edit_object", high).unwrap();
        close(&changed["measurements"]["size_mm"], &[45.0, 40.0, 54.0]);
    }

    #[test]
    fn holes_go_through_or_start_at_the_top() {
        let mut shop = Shop::default();
        let made = shop.make(json!([
            { "name": "plate", "shape": "box", "on": "ground", "place": "middle", "width": 40,
              "depth": 20, "height": 3 },
            { "name": "hole", "shape": "hole", "on": "plate", "place": "middle", "diameter": 5,
              "height": 0 },
            { "name": "pocket", "shape": "box", "action": "remove", "on": "plate", "place": "left",
              "width": 4, "depth": 10, "height": 1 },
            { "name": "screws", "shape": "hole", "on": "plate", "place": "corners", "diameter": 2,
              "height": 0 },
        ]));
        let changes = made["steps"].as_array().unwrap().iter();
        let changes = changes.map(|step| step["volume_change_mm3"].as_f64().unwrap());
        let changes: Vec<_> = changes.collect();
        let round = |diameter: f64| std::f64::consts::PI * diameter * diameter / 4.0 * 3.0;
        let expected = [2400.0, -round(5.0), -40.0, -4.0 * round(2.0)];
        for (change, expected) in changes.iter().zip(expected) {
            assert!((change - expected).abs() < 0.5, "{changes:?}");
        }
    }

    #[test]
    fn round_pieces_stand_on_the_ground() {
        let mut shop = Shop::default();
        let made = shop.make(json!([
            { "name": "ball", "shape": "sphere", "on": "ground", "place": "middle", "diameter": 10,
              "height": 10 },
            { "name": "hat", "shape": "cone", "on": "ball", "place": "middle", "diameter": 8,
              "height": 6 },
        ]));
        let measured = &made["measurements"];
        assert!(
            measured["min_mm"][2].as_f64().unwrap().abs() < 0.02,
            "{measured}"
        );
        let height = measured["size_mm"][2].as_f64().unwrap();
        assert!((height - 16.0).abs() < 0.02, "{measured}");
    }

    #[test]
    fn answers_say_what_is_in_a_wrong_place() {
        let mut shop = Shop::default();
        let mut steps = chair();
        steps[0]["place"] = json!("middle");
        steps[0]["x"] = json!(90);
        let short = |answer| shorten_answer("create_object", answer);
        let apart = short(shop.make(steps));
        let problem = apart["problems"][0].as_str().unwrap();
        assert!(problem.contains("2 pieces"), "{problem}");
        let mut steps = chair();
        steps[2] = json!({ "name": "inside", "shape": "box", "on": "legs", "place": "middle",
            "width": 9, "depth": 9, "height": 2 });
        let hidden = short(shop.make(steps));
        let problem = hidden["problems"][0].as_str().unwrap();
        assert!(problem.contains("“inside”"), "{problem}");
    }

    #[test]
    fn pieces_and_holes_go_on_the_sides_of_any_object() {
        let mut shop = Shop::default();
        let import = ImportModel {
            name: "step.stl".to_owned(),
            content: slicerin_engine::Bytes(include_bytes!("../../../fixtures/step.stl").to_vec()),
            ..ImportModel::default()
        };
        shop.session.run(&import, &()).unwrap();
        let before = shop
            .session
            .call("inspect_object", json!({ "object": 1 }), &());
        let before = before.unwrap();
        let size = |measured: &Value, axis: usize| measured["size_mm"][axis].as_f64().unwrap();
        let cubes = json!({ "object": 1, "steps": [{ "name": "cubes", "shape": "box", "on": "object",
            "place": "all_sides", "width": 2, "depth": 3, "height": 1 }] });
        let made = shop.call("edit_object", cubes).unwrap();
        let after = &made["measurements"];
        for axis in 0..2 {
            assert!(
                (size(after, axis) - size(&before, axis) - 6.0).abs() < 1e-3,
                "{after}"
            );
        }
        let change = made["steps"][1]["volume_change_mm3"].as_f64().unwrap();
        assert!((change - 24.0).abs() < 1e-3, "{made}");
        // The model corrects itself, with only what changes.
        let longer = json!({ "object": 1, "steps": [{ "name": "cubes", "depth": 5 }] });
        let made = shop.call("edit_object", longer).unwrap();
        let after = &made["measurements"];
        assert!(
            (size(after, 0) - size(&before, 0) - 10.0).abs() < 1e-3,
            "{after}"
        );
        let ball = json!({ "object": 1, "steps": [{ "name": "ball", "shape": "sphere", "on": "object",
            "place": "middle", "diameter": 2, "height": 2 }], "remove_steps": ["cubes"] });
        let made = shop.call("edit_object", ball).unwrap();
        let after = &made["measurements"];
        assert!(
            (size(after, 2) - size(&before, 2) - 2.0).abs() < 0.02,
            "{after}"
        );
        assert!((size(after, 0) - size(&before, 0)).abs() < 1e-3, "{after}");

        let mut shop = Shop::default();
        let mut steps = chair();
        steps
            .as_array_mut()
            .unwrap()
            .push(json!({ "name": "slot", "shape": "hole", "on": "back",
            "place": "back_side", "diameter": 10, "height": 0 }));
        let made = shop.make(steps);
        let change = made["steps"][3]["volume_change_mm3"].as_f64().unwrap();
        assert!(
            (change + 25.0 * std::f64::consts::PI * 3.0).abs() < 1.0,
            "{made}"
        );
    }

    #[test]
    fn shapes_are_extruded_from_faces() {
        let mut shop = Shop::default();
        shop.make(
            json!([{ "name": "block", "shape": "box", "on": "ground", "place": "middle",
            "width": 40, "depth": 30, "height": 20 }]),
        );
        let mut extrude = |face: &str, shape: &str, length: f64, action: &str| {
            let request = json!({ "object": 1, "face": face, "shape": shape, "width": 10,
                "diameter": 10, "length": length, "action": action });
            let made = shop.call("extrude", request).unwrap();
            let steps = made["steps"].as_array().unwrap();
            let change = steps.last().unwrap()["volume_change_mm3"].as_f64().unwrap();
            (change, made["measurements"]["size_mm"].clone())
        };
        // A length of nothing means a cube.
        let (change, size) = extrude("all_sides", "box", 0.0, "add");
        assert!((change - 4000.0).abs() < 1e-6, "{change}");
        close(&size, &[60.0, 50.0, 20.0]);
        let (change, size) = extrude("top", "cylinder", 5.0, "add");
        assert!(
            (change - 125.0 * std::f64::consts::PI).abs() < 1.0,
            "{change}"
        );
        close(&size, &[60.0, 50.0, 25.0]);
        let (change, _) = extrude("top", "box", 2.0, "cut");
        assert!(change < 0.0, "{change}");
        // The same once more is another step.
        extrude("all_sides", "box", 3.0, "cut");
        let recipe = shop.session.call("get_recipe", json!({ "object": 1 }), &());
        let steps = recipe.unwrap()["recipe"]["steps"].as_array().unwrap().len();
        assert_eq!(steps, 5);
    }

    #[test]
    fn a_smooth_part_can_still_be_changed() {
        let mut shop = Shop::default();
        shop.make(chair());
        let made = shop.call("smooth_object", json!({ "object": 1, "size": 1 }));
        assert_eq!(made.unwrap()["steps"][3]["name"], "smooth");
        let wide = json!({ "object": 1, "steps": [{ "name": "seat", "width": 60 }] });
        let made = shop.call("edit_object", wide).unwrap();
        let width = made["measurements"]["size_mm"][0].as_f64().unwrap();
        assert!((width - 60.0).abs() < 0.1, "{made}");
    }

    #[test]
    fn a_face_moves_and_the_pieces_can_still_be_changed() {
        let mut shop = Shop::default();
        shop.make(chair());
        let size =
            |made: &Value, axis: usize| made["measurements"]["size_mm"][axis].as_f64().unwrap();
        let before = shop.call("smooth_object", json!({ "object": 1, "size": 1 }));
        let before = size(&before.unwrap(), 2);
        for count in 1..=2 {
            let higher = json!({ "object": 1, "face": "top", "distance": 5 * count });
            let made = shop.call("move_face", higher).unwrap();
            let expected = before + [5.0, 15.0][count - 1];
            assert!((size(&made, 2) - expected).abs() < 0.1, "{made}");
        }
        let wide = json!({ "object": 1, "steps": [{ "name": "seat", "width": 60 }] });
        let made = shop.call("edit_object", wide).unwrap();
        assert!((size(&made, 0) - 60.0).abs() < 0.1, "{made}");
        assert!((size(&made, 2) - before - 15.0).abs() < 0.1, "{made}");
    }

    #[test]
    fn errors_say_what_to_correct() {
        let mut shop = Shop::default();
        let mut fail = |step: Value| {
            let request = json!({ "name": "a", "steps": [step] });
            shop.call("create_object", request).unwrap_err()
        };
        let error = fail(json!({ "name": "base", "shape": "cylinder", "diameter": 5 }));
        let expected = "the step “base” needs a height: write \"height\" in it, in mm";
        assert_eq!(error, expected);
        let error = fail(json!({ "name": "base", "shape": "box", "length": 5 }));
        assert!(error.contains("length"), "{error}");
        let error = fail(json!({
            "name": "a", "shape": "cylinder", "diameter": 5, "height": 5, "on": "b",
        }));
        assert!(error.contains("There are: ground, a"), "{error}");
        let mut steps = chair();
        steps[0]["on"] = json!("back");
        let circle = json!({ "name": "a", "steps": steps });
        let error = shop.call("create_object", circle).unwrap_err();
        assert!(error.contains("stands on itself"), "{error}");
        let error = shop.call("edit_object", json!({ "INVALID_JSON": "{" }));
        assert_eq!(error.unwrap_err(), NOT_JSON);
        assert!(shop.call("edit_object", json!({ "object": 1 })).is_err());
        assert!(shop.call("draw_objects", json!({})).is_err());
    }

    #[test]
    fn the_tools_are_few_and_short() {
        let tools = tools();
        assert_eq!(tools.len(), AS_THEY_ARE.len() + 5);
        let length: usize = tools
            .iter()
            .map(|tool| tool.request.to_string().len())
            .sum();
        // About four letters are a token, and the server reads some hundred tokens per second.
        assert!(length + GUIDE.len() < 12_000, "{length}");
        for name in GUIDE.split('`').skip(1).step_by(2) {
            assert!(tools.iter().any(|tool| tool.name == name), "{name}");
        }
    }
}
