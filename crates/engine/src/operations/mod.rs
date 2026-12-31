//! Everything that can be done with a session.

mod advice;
mod documents;
mod exchange;
mod failure;
mod inspection;
mod modelling;
mod output;
mod photos;
mod pictures;
mod planning;
mod printability;
mod selection;
mod supports;
mod tools;

pub use advice::{
    Alternative, CompareAlternatives, Comparison, Estimate, Needs, NewPlacement, Orientation,
    SuggestOrientations, Suggestions,
};
pub use documents::{
    AdjustSettings, ArrangeBy, ArrangeObjects, ChangeSettings, CreateDocument, Done, GetSettings,
    LayObject, ListObjects, ObjectList, ObjectSummary, OpenJob, PlaceObject, RedoChange,
    RemoveObject, RenameObject, SaveJob, SettingsResponse, TurnObject, UndoChange,
};
pub(crate) use exchange::read_model;
pub use exchange::{
    Bytes, ExportModel, ExportedModel, ImportModel, MakePhotoSheet, ModelFormat, NamedFile,
    PHOTO_ADVICE, PhotoSheet, is_drawing, is_photo, is_scan,
};
pub use failure::{ExportFailure, FailureCase};
pub use inspection::{
    DefectGroup, DefectName, InspectObject, Measurements, RepairSummary, SectionObject,
    SectionSummary,
};
pub(crate) use modelling::materials;
pub use modelling::{
    Axis, Combination, CombineObjects, CopyObject, CreateObject, CutMark, CutObject, CutSide,
    CutTool, EdgeList, EdgeSummary, EditObject, ExactFace, FaceList, FaceName, FaceSummary,
    GetRecipe, ListEdges, ListFaces, MadeObject, RecipeResponse, Side, SplitObject, StepChange,
    StepSummary,
};
pub(crate) use output::report;
pub use output::{Deposit, Gcode, Report, VerifyPlan, WriteGcode};
pub use photos::{
    CheckPhotos, CheckedPhoto, PhotoCheck, PhotoGap, PhotoHint, PhotoLook, PhotoPlace, PhotoStep,
    PhotoVerdict, SmallPicture, check_looks, look_at_frame, look_at_photo,
};
pub use pictures::{DrawLayer, DrawObjects, LegendEntry, Picture};
pub use planning::{
    DiagnosticGroup, DiagnosticPlace, Occurrence, PlanId, PlanObjects, PlanSummary, PreparedPlan,
};
pub use printability::{CheckObject, Printability, PrintabilityIssue, PrintabilityName};
pub(crate) use selection::Selection;
pub use selection::{
    ClearSelection, CurrentSelection, EditSelection, GetSelection, HoleList, HoleName, HoleSummary,
    ListHoles, Select, SelectionAction, SelectionEdit, SelectionKind, SelectionShape,
    SelectionSummary,
};
pub use supports::{
    ChooseSupports, ListOverhangs, OverhangList, OverhangShape, OverhangSummary, SupportChoice,
};
pub use tools::{
    ForgetTool, KeepTool, KeptTool, ListTools, NamedTool, ToolLibrary, ToolList, ToolPlace, UseTool,
};

use schemars::{JsonSchema, Schema, schema_for};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use slicerin_cam::monitor::Monitor;

use crate::error::{CallError, OperationError};
use crate::session::Session;

/// A request to a [`Session`].
///
/// It has no pointers and no files of the host, only identifiers and values, so it can come
/// from another process or another computer.
pub trait Operation: Serialize + DeserializeOwned + JsonSchema {
    /// The answer.
    type Response: Serialize + JsonSchema;

    /// Its name, in the style of `list_objects`.
    const NAME: &'static str;
    /// What it does, in one sentence.
    const SUMMARY: &'static str;
    /// What it changes.
    const EFFECT: Effect;
    /// Whether repeating it has no further effect.
    const IS_IDEMPOTENT: bool;

    /// Does it. Use [`Session::run`].
    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<Self::Response, OperationError>;
}

/// What an operation changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Nothing in the document. It may calculate and keep a result.
    ReadOnly,
    /// The document, in a way that can be undone.
    Undoable,
    /// The document, and it cannot be undone.
    Destructive,
}

/// An operation for clients that do not know it yet.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Description {
    /// Its name.
    pub name: &'static str,
    /// What it does.
    pub summary: &'static str,
    /// What it changes.
    pub effect: Effect,
    /// Whether repeating it has no further effect.
    pub is_idempotent: bool,
    /// JSON Schema of the request.
    pub request: Schema,
    /// JSON Schema of the response.
    pub response: Schema,
}

/// An operation without its types.
struct Entry {
    name: &'static str,
    describe: fn() -> Description,
    call: fn(&mut Session, Value, &dyn Monitor) -> Result<Value, CallError>,
}

const fn entry<O: Operation>() -> Entry {
    Entry {
        name: O::NAME,
        describe: || Description {
            name: O::NAME,
            summary: O::SUMMARY,
            effect: O::EFFECT,
            is_idempotent: O::IS_IDEMPOTENT,
            request: schema_for!(O),
            response: schema_for!(O::Response),
        },
        call: |session, request, monitor| {
            let request: O = serde_json::from_value(request).map_err(CallError::Request)?;
            let response = session.run(&request, monitor)?;
            serde_json::to_value(response).map_err(CallError::Response)
        },
    }
}

const OPERATIONS: &[Entry] = &[
    entry::<CreateDocument>(),
    entry::<OpenJob>(),
    entry::<SaveJob>(),
    entry::<ListObjects>(),
    entry::<RemoveObject>(),
    entry::<RenameObject>(),
    entry::<PlaceObject>(),
    entry::<TurnObject>(),
    entry::<LayObject>(),
    entry::<ArrangeObjects>(),
    entry::<UndoChange>(),
    entry::<RedoChange>(),
    entry::<GetSettings>(),
    entry::<ChangeSettings>(),
    entry::<AdjustSettings>(),
    entry::<ListTools>(),
    entry::<KeepTool>(),
    entry::<UseTool>(),
    entry::<ForgetTool>(),
    entry::<ImportModel>(),
    entry::<ExportModel>(),
    entry::<MakePhotoSheet>(),
    entry::<CheckPhotos>(),
    entry::<CreateObject>(),
    entry::<GetRecipe>(),
    entry::<ListEdges>(),
    entry::<ListFaces>(),
    entry::<ListHoles>(),
    entry::<Select>(),
    entry::<GetSelection>(),
    entry::<ClearSelection>(),
    entry::<EditSelection>(),
    entry::<ListOverhangs>(),
    entry::<ChooseSupports>(),
    entry::<EditObject>(),
    entry::<CopyObject>(),
    entry::<CombineObjects>(),
    entry::<SplitObject>(),
    entry::<CutObject>(),
    entry::<InspectObject>(),
    entry::<CheckObject>(),
    entry::<SectionObject>(),
    entry::<DrawObjects>(),
    entry::<SuggestOrientations>(),
    entry::<CompareAlternatives>(),
    entry::<PlanObjects>(),
    entry::<DrawLayer>(),
    entry::<VerifyPlan>(),
    entry::<WriteGcode>(),
    entry::<ExportFailure>(),
];

/// What an AI model should know before it uses the operations. Each host adds what it does in its
/// own way, such as files.
pub const GUIDE: &str = "\
Slicerin prepares 3D models for printing, and for cutting with a laser or milling. There is one document with objects and settings. Lengths \
are in millimetres, angles in radians unless a name ends in `_deg`, X is to the right, Y to the \
back and Z up; the origin of a placement is the middle of the bed.
You can make parts, change them and prepare their print.
The setting `profile` chooses the machine: `printer`, `laser` (settings in `laser`) or `mill` (settings in \
`mill`). Change it with `adjust_settings`, for example {\"changes\": {\"profile\": \"laser\"}}. A laser cuts flat \
parts out of a sheet, best from an SVG or DXF drawing. A mill removes material from above only, and the \
part must be reachable from there. If the machine has rotary axes (axes, in the section rotary of `mill`), it also turns the part and mills \
the sides that need it, found by itself; ask the user which axes there are, and whether they are in the table or in a head that tilts (place, in the same section): \
a head also needs the measured height of its pivot (pivot_mm). For round or carved parts with overhangs, the finish \
leaning (finish, in the section process of `mill`) goes around the part while the axes turn; it needs a ball end and takes longer to plan. Power, speeds and depths depend on the material and the machine: \
never present the defaults as safe, and tell the user to try them on waste. The user may keep milling tools with \
their speeds: look at `list_tools` before you ask for sizes, and put one into the settings with `use_tool`.
A printer can also make curved layers (layer_shape \"conformal\", in the section process), which follow the top of the part \
instead of making steps. Propose them for tops that are almost level but curved, such as lenses, wings, shells or keycaps, and not for \
steep, flat or very detailed parts. Ask the user first to measure the nozzle and the head (nozzle_length_mm, head_diameter_mm, nozzle_tip_mm and \
nozzle_cone_deg, in the section machine): with wrong values the head could hit the print. If a diagnostic says that only a part of the \
top is followed, tell the user what limits it.
A smaller step is layer_shape \"antialiased\" (Z anti-aliasing): the layers stay flat, and only the beads that nothing covers move by at most half a \
layer to the surface. Propose it if the user sees steps on a gentle slope of a part that is otherwise steep, tall or detailed, or if the head has too little \
room for curved layers. With layer_shape \"conformal_antialiased\" the layers are curved and their beads hide the steps that remain: propose it if the top is \
followed only partly. Beads can only rise if max_layer_height_mm is more than layer_height_mm. Both need a printer whose Z axis moves precisely, and the size of the nozzle tip (nozzle_tip_mm).
What hangs in the air needs supports. `list_overhangs` finds these surfaces, and `choose_supports` decides for each one, for all or for none; without a \
choice, the setting supports (in the section process) decides for all. Bridges of up to 30 mm between two sides are \
left out then (is_bridge), unless support_skip_bridges is off. High and thin supports need support_ties. The support_style \
\"organic\" makes branches that touch the part less and need less material, best for rounded and detailed parts; \"lines\" is firmer, best for large level \
areas.
If planning fails or the program is not safe although the objects and the settings are right, it is a defect of Slicerin: say so, and that \
it can be exported as a small file for diagnosis.
To make a part, describe it to yourself with its main dimensions first, and ask the user about those \
that are missing and matter. Then use `create_object` with a recipe: named parameters for the \
dimensions that may change, and one step for each feature, with a name that the user would \
understand. Read what each step did: one that changed no volume is in the wrong place. Look at the \
result with `draw_objects` from several sides, and use `check_object`. To change a part, read \
`get_recipe` and send only the differences with `edit_object`; this also drills, cuts and extends \
imported models. To extrude something from a face or to cut into it, add or remove a shape with \"on\": \
it chooses the face by the direction that it looks to, and `list_faces` shows the faces. To make a part higher, a wall thicker or a hole wider, push or pull the whole face with the step \"move_face\"; the shape \"face_outline\" makes a lid or a rim from the outline of a face. Make the form first, and finish it afterwards: `list_edges` shows which edges can \
become round or get a chamfer. Other steps flatten a surface, erase a detail in a box, smooth a rough \
surface such as that of a scan, refine a coarse round one, simplify a heavy one, add a texture, and twist, taper or bend the part. Shapes include \
threads, outlines of letters, and outlines along a path in space. `split_object` cuts an object into equal pieces, `cut_object` cuts it with a plane or a box, and `copy_object` and `combine_objects` work with whole parts. Holes come out a little \
narrower than drawn, so give screws about 0.2 to 0.4 mm more diameter.
The user can point at a part of an object: when they say \"this hole\", \"here\" or \"the selected face\", call \
`get_selection` first. It gives the place in the coordinates of the recipe, for any step, and what `edit_selection` \
can do: fill a hole or make an object that fits into it, repair defects, or change a surface or its edges. You can also point: `select` \
shows the user a place, and `list_holes` finds all holes. A model with defects is repaired with the step \"repair\".
A file with points of a real object (a scan) becomes an object whose first step, a scan, calculates \
the surface through them. It is always closed: `inspect_object` tells which part was measured and \
where it is a guess, so look there first and tell the user. Usual next steps, all with \
`edit_object`: set \"within\" of the scan to a box that leaves out the table and everything around the \
object; correct its size with \"scale\", from a distance that the user measured; change \"detail_mm\", \
larger against noise; and cut a guessed underside flat with a box. If the axes are not those \
of the object, turn it with `turn_object` or `lay_object`. It is a surface without dimensions: to get \
a part with exact holes and faces, measure the scan and make a new part with a recipe.
Photos of an object also become a part, with one step, photos. The object must stand on the printed \
sheet for photos, which gives the real size, and its instructions say how to take them. \
Check the photos before you make the part: this tells at once which ones to take again and which sides are missing. \
`inspect_object` tells which photos were left out and how exact the points are. If too much is a guess, \
ask for more photos of that side.";

/// All operations.
///
/// # References
///
/// - [JSON Schema](https://json-schema.org)
pub fn catalogue() -> Vec<Description> {
    OPERATIONS.iter().map(|entry| (entry.describe)()).collect()
}

impl Session {
    /// Does what a request in JSON asks for, given the name of the operation. It is
    /// [`run`](Self::run) for clients that only know the [`catalogue`].
    pub fn call(
        &mut self,
        name: &str,
        request: Value,
        monitor: &dyn Monitor,
    ) -> Result<Value, CallError> {
        let entry = OPERATIONS.iter().find(|entry| entry.name == name);
        let entry = entry.ok_or_else(|| CallError::Unknown(name.to_owned()))?;
        (entry.call)(self, request, monitor)
    }
}
