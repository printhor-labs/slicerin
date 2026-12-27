//! Models from files.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use schemars::JsonSchema;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use slicerin_cam::monitor::Monitor;
use slicerin_formats::photo;
use slicerin_formats::ply::{has_faces, is_ply};
use slicerin_formats::three_mf::{self, Exported};
use slicerin_formats::{
    Limits, NamedModel, dxf, import_3mf, import_cloud, import_ply, import_stl, stl, svg,
};
use slicerin_kernel::{Bounds2, Model, Point2, Point3, Tolerance};

use super::modelling::{make, materials, recipe};
use super::{Effect, ObjectList, Operation};
use crate::document::{Command, Object, ObjectId, Origin, Placed, Turned};
use crate::error::OperationError;
use crate::placement::Placement;
use crate::recipe::{
    Action, Body, Cloud, FileReference, ModelReference, Photos, Recipe, Scan, ScanFile, ScanJob,
    ScanScale, Shape,
};
use crate::session::Session;
use crate::sheet::read_drawing;

/// The content of a file. In JSON, it is text in Base64.
///
/// # References
///
/// - [Base64](https://en.wikipedia.org/wiki/Base64)
#[derive(Debug, Clone, PartialEq, Eq, Default, JsonSchema)]
pub struct Bytes(#[schemars(with = "String", extend("contentEncoding" = "base64"))] pub Vec<u8>);

impl Serialize for Bytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map(Self).map_err(D::Error::custom)
    }
}

/// Distance between new objects and those that are already there, in mm.
const GAP: f64 = 5.0;

/// How a ZIP archive starts, and so a 3MF file.
const ZIP: &[u8] = b"PK\x03\x04";

/// Adds the objects of an STL, 3MF or PLY file, an SVG or DXF drawing, the object that was scanned as points in a PLY or
/// XYZ file, or the object that several photos show (JPEG or PNG). The unit of STL and PLY models
/// is taken to be the millimetre.
///
/// A drawing in SVG or DXF becomes a plate of 3 mm, whose thickness changes with the scale along Z.
/// A closed line inside another one is a hole. A laser follows the exact lines of the drawing: it cuts
/// closed ones, draws open ones on the surface, and can engrave the areas that have a colour. After
/// other changes than moving, scaling or turning it on the bed, it follows the outline of the part.
///
/// Photos need the sheet of `make_photo_sheet` under the object. Give the first one here and the
/// rest in `others`. They become an object with one step, `photos`.
///
/// A scan becomes an object with one step, `scan`, whose options can be changed with `edit_object`.
/// `inspect_object` tells how well its surface is known.
///
/// The objects of a 3MF file keep their places with respect to each other, with the middle of
/// all of them in the middle of the bed. If something is there already, they go to its right.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportModel {
    /// Name of the file, without folders.
    pub name: String,
    /// Its content.
    pub content: Bytes,
    /// An object that they take the place of, in the same change.
    #[serde(default)]
    pub replaces: Option<ObjectId>,
    /// Only for scans and photos: more files of the same object, seen from other sides. Each scan
    /// is moved onto those before it, which it must overlap. All files must be of the same kind.
    #[serde(default)]
    pub others: Vec<NamedFile>,
    /// Only for scans and photos: an object made of scans or of photos that these are added to, as
    /// other views of it.
    #[serde(default)]
    pub joins: Option<ObjectId>,
    /// Only for scans: how many mm a unit of the file is. By default 1, or 1000 if the object would
    /// be smaller than 2 mm, because then the file is probably in metres.
    #[serde(default)]
    pub unit_mm: Option<f64>,
    /// Whether to use only the points of a PLY file that also has faces, to calculate its
    /// surface again. This closes the holes of a damaged model.
    #[serde(default)]
    pub as_points: bool,
}

/// A file.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NamedFile {
    /// Its name, without folders.
    pub name: String,
    /// Its content.
    pub content: Bytes,
}

impl Operation for ImportModel {
    type Response = ObjectList;
    const NAME: &'static str = "import_model";
    const SUMMARY: &'static str = "Adds the objects of an STL, 3MF or PLY file, a drawing (SVG or DXF), or an object from a scan \
         (points in PLY or XYZ) or from photos (JPEG or PNG).";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<ObjectList, OperationError> {
        if self.has_points() || is_photo(&self.content.0) {
            return self.import_scan(session, monitor);
        }
        if self.joins.is_some() || self.unit_mm.is_some() || !self.others.is_empty() {
            let name = self.name.clone();
            return Err(OperationError::NotCloud { name });
        }
        let objects = objects_of(session, &self.name, &self.content.0)?;
        add_objects(session, objects, self.replaces)
    }
}

/// The objects of a file with a model. A session that defers does not read large ones itself.
pub(super) fn objects_of(
    session: &Session,
    name: &str,
    content: &[u8],
) -> Result<Vec<Object>, OperationError> {
    /// The size of a file that is read in some milliseconds, in bytes.
    const SMALL: usize = 150_000;
    if !session.is_deferring || content.len() <= SMALL {
        return read_model(name, content, &session.tolerance);
    }
    let file = FileReference::new(name, content);
    let ready = session.ready_files.iter().find(|ready| ready.file == file);
    ready
        .map(|ready| ready.objects.clone())
        .ok_or_else(|| OperationError::NeedsScan(Box::new(ScanJob::file(name, content))))
}

/// A format for models.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub enum ModelFormat {
    /// 3MF, an open format with units, names and several objects. Nothing is rounded.
    #[default]
    #[serde(rename = "3mf")]
    ThreeMf,
    /// STL, for programs that read nothing else. It has only triangles: no unit, which is the
    /// millimetre, and no names. All objects become one.
    #[serde(rename = "stl")]
    Stl,
}

impl ModelFormat {
    /// The end of the names of its files, after the point.
    pub fn extension(self) -> &'static str {
        match self {
            Self::ThreeMf => "3mf",
            Self::Stl => "stl",
        }
    }

    /// The format of a file with this name.
    pub fn of_file(name: &str) -> Option<Self> {
        let extension = name.rsplit_once('.')?.1;
        let mut all = [Self::ThreeMf, Self::Stl].into_iter();
        all.find(|format| extension.eq_ignore_ascii_case(format.extension()))
    }
}

/// Writes objects as a file for other programs, with all their changes, scaled and turned as they
/// stand on the bed.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportModel {
    /// The objects. By default all of them.
    #[serde(default)]
    pub objects: Vec<ObjectId>,
    /// The format.
    #[serde(default)]
    pub format: ModelFormat,
}

/// Objects as a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ExportedModel {
    /// The content of the file.
    pub content: Bytes,
    /// The objects in it.
    pub objects: Vec<ObjectId>,
    /// How many triangles they have. The curved surfaces of a recipe are triangles too, which are
    /// at most 0.01 mm away from them.
    pub triangles: usize,
}

impl Operation for ExportModel {
    type Response = ExportedModel;
    const NAME: &'static str = "export_model";
    const SUMMARY: &'static str =
        "Writes objects, imported or made here, with all their changes as a 3MF or STL file.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<ExportedModel, OperationError> {
        let document = session.document();
        let mut ids = self.objects.clone();
        if ids.is_empty() {
            ids.extend(document.objects.keys());
        }
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Err(OperationError::NoObjects);
        }
        let room = document.settings.work_space();
        let mut parts = Vec::with_capacity(ids.len());
        for id in &ids {
            let placed = document.object(*id)?;
            let solid = placed.solid(&session.tolerance)?;
            let origin = placed.placement.origin(&solid, room.width, room.depth);
            parts.push((&placed.object.title, solid, Point3::ORIGIN - origin));
        }
        let triangles = parts
            .iter()
            .map(|(_, solid, _)| solid.mesh().triangles().len());
        let triangles = triangles.sum();
        let content = match self.format {
            ModelFormat::ThreeMf => {
                let objects = parts.iter().map(|(name, solid, shift)| Exported {
                    name,
                    solid,
                    shift: *shift,
                });
                let objects: Vec<_> = objects.collect();
                three_mf::write(&objects)
                    .map_err(|error| OperationError::Export(error.to_string()))?
            }
            ModelFormat::Stl => stl::write(parts.iter().flat_map(|(_, solid, shift)| {
                let corners = solid.mesh().corners();
                corners.map(|corners| corners.map(|corner| corner + *shift))
            })),
        };
        Ok(ExportedModel {
            content: Bytes(content),
            objects: ids,
            triangles,
        })
    }
}

/// Whether a file is a photo, as far as its first bytes tell.
pub fn is_photo(bytes: &[u8]) -> bool {
    photo::is_photo(bytes)
}

/// Whether a file has a drawing, as far as its first bytes tell.
pub fn is_drawing(bytes: &[u8]) -> bool {
    svg::is_svg(bytes) || dxf::is_dxf(bytes)
}

/// Whether a file has the points of a scan, and no surface.
pub fn is_scan(name: &str, bytes: &[u8]) -> bool {
    if is_ply(bytes) {
        !has_faces(bytes)
    } else if is_drawing(bytes) {
        false
    } else {
        has_list_name(name)
    }
}

/// Whether the name of a file says that it is a list of points. The content could also be that of a
/// table.
fn has_list_name(name: &str) -> bool {
    const NAMES: [&str; 6] = ["xyz", "xyzn", "pts", "asc", "txt", "csv"];
    let extension = name.rsplit_once('.').map(|(_, extension)| extension);
    extension.is_some_and(|found| NAMES.iter().any(|name| found.eq_ignore_ascii_case(name)))
}

impl ImportModel {
    fn has_points(&self) -> bool {
        let bytes = &self.content.0;
        self.as_points && is_ply(bytes) || is_scan(&self.name, bytes)
    }

    fn import_scan(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<ObjectList, OperationError> {
        /// Smallest size of an object whose file is in mm.
        const SMALLEST: f64 = 2.0;
        let content = &self.content.0;
        let are_photos = is_photo(content);
        let same_kind = |other: &NamedFile| is_photo(&other.content.0) == are_photos;
        if let Some(other) = self.others.iter().find(|other| !same_kind(other)) {
            let name = other.name.clone();
            return Err(OperationError::MixedScan { name });
        }
        if are_photos && self.unit_mm.is_some() {
            let name = self.name.clone();
            return Err(OperationError::NotCloud { name });
        }
        let mut materials = materials(session);
        let mut files = Vec::new();
        let others = self.others.iter();
        let others = others.map(|other| (&other.name, &other.content.0));
        for (name, content) in std::iter::once((&self.name, content)).chain(others) {
            let file = FileReference::new(name, content);
            files.push(file.clone());
            materials.clouds.push(Arc::new(Cloud {
                file,
                content: Arc::from(&**content),
            }));
        }
        if let Some(id) = self.joins {
            let placed = session.document().object(id)?;
            let mut recipe = recipe(&placed.object);
            let title = placed.object.title.clone();
            // Other steps may follow, but the scan is the first one.
            match recipe.steps.first_mut().map(|step| &mut step.action) {
                Some(Action::Add(Body {
                    shape: Shape::Scan(scan),
                    ..
                })) if !are_photos => scan.files.extend(files.into_iter().map(unplaced)),
                Some(Action::Add(Body {
                    shape: Shape::Photos(photos),
                    ..
                })) if are_photos => photos.files.extend(files),
                _ => return Err(OperationError::NotScan { object: id }),
            }
            let (object, _) = make(session, &title, &recipe, &materials, monitor)?;
            session
                .history
                .apply(Command::Reshape(id, Arc::new(object)))?;
            let mut list = ObjectList::new(session.document());
            list.objects.retain(|summary| summary.object == id);
            return Ok(list);
        }
        let name = self.name.rsplit_once('.');
        let name = name.map_or(self.name.as_str(), |(name, _)| name);
        if are_photos {
            let recipe = Recipe::of_scan(Shape::Photos(Photos {
                files,
                detail_mm: None,
                within: None,
            }));
            // Cameras give photos a number, which says nothing about the object.
            let (object, _) = make(session, "Photographed object", &recipe, &materials, monitor)?;
            return add_objects(session, vec![object], self.replaces);
        }
        let cloud = import_cloud(content, &Limits::default())?;
        let size = cloud
            .bounds()
            .map_or(0.0, |bounds| bounds.size().max_norm());
        let guess = (size < SMALLEST).then_some(1000.0);
        let unit = self.unit_mm.or(guess).filter(|unit| *unit != 1.0);
        let recipe = Recipe::of_scan(Shape::Scan(Scan {
            files: files.into_iter().map(unplaced).collect(),
            scale: unit.map(|unit| ScanScale::Unit(unit.into())),
            detail_mm: None,
            within: None,
            aligned: false,
        }));
        let (object, _) = make(session, name, &recipe, &materials, monitor)?;
        add_objects(session, vec![object], self.replaces)
    }
}

/// A scan as it is in its file.
fn unplaced(file: FileReference) -> ScanFile {
    ScanFile {
        file,
        turn: Vec::new(),
        at_mm: Default::default(),
    }
}

/// Returns the sheet with marks that must lie under an object while photos of it are taken.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MakePhotoSheet {}

/// The sheet, ready to print.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct PhotoSheet {
    /// The content of a PDF file with one page of size A4.
    pub content: Bytes,
    /// How to print it and how to take the photos.
    pub instructions: String,
}

/// What people have to know about photos.
pub const PHOTO_ADVICE: &str = "\
Print the sheet on white, matt A4 paper in actual size (100 %), and check that its line is 100 mm long. \
Lay it flat and put the object in the middle. Do not move either of them afterwards. \
Take 20 to 40 sharp JPEG photos in a circle around it: one ring from about 30° above the table and one from \
about 60°, with 10° to 20° between neighbours. Keep the same lens and do not zoom. The object should fill a \
third to half of each photo, with many marks around it. Even light without flash is best. \
On a surface with a texture, all of the shape is measured. A plain or shiny object gets its shape from its \
outlines, which do not show hollows, and it must not be white or black like the sheet. Spots of a pen, tape \
or chalk help, and transparent objects need a matt powder.";

impl Operation for MakePhotoSheet {
    type Response = PhotoSheet;
    const NAME: &'static str = "make_photo_sheet";
    const SUMMARY: &'static str = "Returns the sheet to print and put under an object before taking photos of it, as a PDF file.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, _: &mut Session, _: &dyn Monitor) -> Result<PhotoSheet, OperationError> {
        Ok(PhotoSheet {
            content: Bytes(slicerin_reconstruct::photo_sheet().into_bytes()),
            instructions: PHOTO_ADVICE.to_owned(),
        })
    }
}

/// Adds objects where there is room for them, and returns only those.
pub(super) fn add_objects(
    session: &mut Session,
    objects: Vec<Object>,
    replaces: Option<ObjectId>,
) -> Result<ObjectList, OperationError> {
    let document = session.document();
    let first = document.next;
    let others = document.objects.iter();
    let others = others.filter(|(id, _)| Some(**id) != replaces);
    let mut taken = Vec::new();
    for (_, placed) in others {
        let solid = placed.solid(&session.tolerance)?;
        taken.push(placed.placement.footprint(&solid));
    }
    let objects = beside(objects, &taken);
    session.history.apply(Command::Add { objects, replaces })?;
    let mut list = ObjectList::new(session.document());
    list.objects.retain(|summary| summary.object >= first);
    Ok(list)
}

/// Places the objects of a file as they are in it, but not where others are.
fn beside(objects: Vec<Object>, taken: &[Bounds2]) -> Vec<Placed> {
    let boxes = objects.iter().map(|object| {
        let bounds = object.solid.bounds();
        let corner = |corner: Point3| Bounds2::from_point(Point2::new(corner.x, corner.y));
        corner(bounds.min()).union(corner(bounds.max()))
    });
    let boxes: Vec<Bounds2> = boxes.collect();
    let Some(all) = boxes.iter().copied().reduce(Bounds2::union) else {
        return Vec::new();
    };
    let middle = all.center();
    let shifted = |index: usize, shift: f64| {
        let offset = boxes[index].center() - middle;
        Placement {
            offset_mm: [offset.x + shift, offset.y],
            ..Placement::default()
        }
    };
    let is_free = (0..objects.len()).all(|index| {
        let place = shifted(index, 0.0).footprint(&objects[index].solid);
        let place = place.expanded(GAP).unwrap_or(place);
        taken.iter().all(|other| !place.intersects(*other))
    });
    let right = taken
        .iter()
        .map(|other| other.max().x)
        .fold(f64::MIN, f64::max);
    let shift = if is_free {
        0.0
    } else {
        right + GAP + all.size().x / 2.0
    };
    let placed = objects
        .into_iter()
        .enumerate()
        .map(|(index, object)| Placed {
            placement: shifted(index, shift),
            ..object.into()
        });
    placed.collect()
}

/// All objects of a file, in the order of the file.
pub(crate) fn read_model(
    name: &str,
    bytes: &[u8],
    tolerance: &Tolerance,
) -> Result<Vec<Object>, OperationError> {
    if is_drawing(bytes) {
        return Ok(vec![read_drawing(name, bytes, tolerance)?]);
    }
    let limits = Limits::default();
    let models = if bytes.starts_with(ZIP) {
        import_3mf(bytes, &limits, tolerance)?
    } else {
        vec![NamedModel {
            name: String::new(),
            imported: match is_ply(bytes) {
                true => import_ply(bytes, &limits, tolerance)?.ok_or(OperationError::NotSolid)?,
                false => import_stl(bytes, &limits, tolerance)?,
            },
        }]
    };
    let is_alone = models.len() == 1;
    let file = FileReference::new(name, bytes);
    let objects = (0..).zip(models).map(
        |(
            item,
            NamedModel {
                name: title,
                imported,
            },
        )| {
            let Model::Solid(solid) = imported.model else {
                return Err(OperationError::NotSolid);
            };
            let title = match title.trim() {
                "" if is_alone => name.to_owned(),
                "" => format!("{name}, object {}", item + 1),
                title => title.to_owned(),
            };
            let file = file.clone();
            Ok(Object {
                title,
                origin: Origin::File(ModelReference { file, item }),
                solid,
                repairs: imported.repairs,
                turned: Turned::default(),
                outlines: None,
            })
        },
    );
    objects.collect()
}
