//! Services of Slicerin: complete tasks on a document.
//!
//! A [`Session`] holds a document with its history. Everything that can be done with it is
//! an [`Operation`]: a request that can be serialised, with a response that can be too.
//! The command line and the user interface run the same operations, and an AI client will
//! as well. [`catalogue`] lists them with their JSON Schemas.
//!
//! ```
//! use slicerin_engine::{ChangeSettings, Session, UndoChange};
//!
//! let mut session = Session::default();
//! let mut settings = session.settings().clone();
//! settings.process.walls = 3;
//! session.run(&ChangeSettings { settings }, &())?;
//! assert_eq!(session.settings().process.walls, 3);
//! session.run(&UndoChange {}, &())?;
//! assert_eq!(session.settings().process.walls, 2);
//! # Ok::<_, slicerin_engine::OperationError>(())
//! ```
//!
//! # References
//!
//! - [Service layer pattern](https://en.wikipedia.org/wiki/Service_layer_pattern)

mod document;
mod drawing;
mod error;
mod firmware;
mod job;
mod milled;
mod operations;
mod placement;
mod recipe;
mod removal;
mod scene;
mod session;
mod settings;
mod sheet;
mod stages;
mod template;
mod view;
mod wanted;

pub use document::{Form, ObjectId};
pub use error::{CallError, OperationError, RecipeError};
pub use firmware::{FirmwareCheck, FirmwareNote, Mismatch, check_firmware};
pub use job::{JobFile, JobObject};
pub use operations::{
    AdjustSettings, Alternative, ArrangeBy, ArrangeObjects, Axis, Bytes, ChangeSettings,
    CheckObject, CheckPhotos, CheckedPhoto, ChooseSupports, ClearSelection, Combination,
    CombineObjects, CompareAlternatives, Comparison, CopyObject, CreateDocument, CreateObject,
    CurrentSelection, CutMark, CutObject, CutSide, CutTool, DefectGroup, DefectName, Deposit,
    Description, DiagnosticGroup, DiagnosticPlace, Done, DrawLayer, DrawObjects, EdgeList,
    EdgeSummary, EditObject, EditSelection, Effect, Estimate, ExactFace, ExportFailure,
    ExportModel, ExportedModel, FaceList, FaceName, FaceSummary, FailureCase, ForgetTool, GUIDE,
    Gcode, GetRecipe, GetSelection, GetSettings, HoleList, HoleName, HoleSummary, ImportModel,
    InspectObject, KeepTool, KeptTool, LayObject, LegendEntry, ListEdges, ListFaces, ListHoles,
    ListObjects, ListOverhangs, ListTools, MadeObject, MakePhotoSheet, Measurements, ModelFormat,
    NamedFile, NamedTool, Needs, NewPlacement, ObjectList, ObjectSummary, Occurrence, OpenJob,
    Operation, Orientation, OverhangList, OverhangShape, OverhangSummary, PHOTO_ADVICE, PhotoCheck,
    PhotoGap, PhotoHint, PhotoLook, PhotoPlace, PhotoSheet, PhotoStep, PhotoVerdict, Picture,
    PlaceObject, PlanId, PlanObjects, PlanSummary, PreparedPlan, Printability, PrintabilityIssue,
    PrintabilityName, RecipeResponse, RedoChange, RemoveObject, RenameObject, RepairSummary,
    Report, SaveJob, SectionObject, SectionSummary, Select, SelectionAction, SelectionEdit,
    SelectionKind, SelectionShape, SelectionSummary, SettingsResponse, Side, SmallPicture,
    SplitObject, StepChange, StepSummary, SuggestOrientations, Suggestions, SupportChoice,
    ToolLibrary, ToolList, ToolPlace, TurnObject, UndoChange, UseTool, VerifyPlan, WriteGcode,
    catalogue, check_looks, is_drawing, is_photo, is_scan, look_at_frame, look_at_photo,
};
pub use placement::Placement;
pub use recipe::{
    Action, Body, Border, Dimension, DimensionError, EdgeName, Edges, Face, FileReference,
    FontName, JobKind, LatticeName, ModelReference, Outline, Path, PathPiece, PhotoLeftOut,
    PhotoSummary, Photos, Piece, Range, Recipe, Repeat, Scan, ScanAlignment, ScanFile, ScanGap,
    ScanJob, ScanScale, ScanSummary, Shape, Step, TextureName, TextureSide, Turn, scan_surface,
};
pub use scene::{Scene, ScenePart, ScenePlan};
pub use session::Session;
pub use settings::{Profile, Settings, WorkSpace};
pub use slicerin_cam::monitor::{
    Diagnostic, DiagnosticCode, Evidence, FloatingPiece, Monitor, Portion, Severity, Stage,
};
pub use slicerin_cam::settings::{Controller, InvalidSetting};
pub use slicerin_cut::{CutProcess, CutSettings, Filled, LaserMachine, SheetSettings};
pub use slicerin_fdm::{
    Firmware, InfillPattern, LayerShape, MachineSettings, MaterialSettings, PressureAdvance,
    PrimeLine, ProcessSettings, Seam, SolidPattern, SupportStyle,
};
// A host carries the bytes between it and the printer.
pub use slicerin_gcode::{FirmwareReport, Outcome, Protocol, RehearsalError, Stream, StreamState};
// Hosts that draw or let the user point at something need some geometry.
pub use milled::{Difference, Milled};
pub use removal::{Remains, Removal, Turned};
pub use slicerin_kernel::{
    Affine3, Bounds3, Cutter, HeightField, InfiniteLine, Intersection, MaterialField, Plane,
    Point2, Point3, Rotation3, Vec3,
};
pub use slicerin_mill::{
    ClearingPattern, CutterSettings, DrillSettings, FinishPattern, FinisherSettings, MillMachine,
    MillProcess, MillSettings, RotaryAxes, RotaryPlace, RotarySettings, StockSettings, WorkOrigin,
};
pub use slicerin_motion::{CONTACT, Clock, Instant, Role, Tool};
pub use stages::{StageFile, stage_files};
pub use view::{Change, Moment, Movement, Preview, Tools};
pub use wanted::{Region, Wanted};
