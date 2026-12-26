//! Objects that were measured: point clouds as a shape of a recipe.
//!
//! The surface of a scan takes seconds, while other steps are quick. So results are kept, and the
//! same scan with the same options is never calculated twice. A host that must not wait can let
//! something else calculate it, such as a worker of the browser: see [`ScanJob`].

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_formats::{Limits, import_cloud, photo};
use slicerin_kernel::{Affine3, Bounds3, PackedSolid, Point3, Solid, Tolerance, Vec3};
use slicerin_reconstruct::{
    Options, Photo, PhotoError, PhotoOptions, PhotoReport, PhotoUse, ReconstructError,
    Reconstruction, Stopped, reconstruct, reconstruct_photos,
};

use super::away::{PackedObject, PackedPart, PartRequest, ReadyFile, ReadyPart, unpack};
use super::smooth::{PackedSmooth, SmoothRequest, Smoothed};
use super::{Dimension, FileReference, Range, Turn};
use crate::error::{OperationError, RecipeError};

/// The surface through the points of one or several scans of the same object. It is always closed:
/// where nothing was measured, a smooth surface is guessed, and `inspect_object` tells where.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scan {
    /// The scans. Each one is moved onto those before it, which it must overlap.
    pub files: Vec<ScanFile>,
    /// The size of the coordinates. By default they are in mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<ScanScale>,
    /// Size of the smallest details, in mm. By default it follows from the distance between the
    /// points and their noise. Larger values give a smoother surface, and smaller ones need more
    /// time and may show the noise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_mm: Option<Dimension>,
    /// Only the points in this box are used, for example to leave out the table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<Range>,
    /// Whether the scans are already in the right place with respect to each other, so that they
    /// are not moved.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub aligned: bool,
}

/// The surface of an object from photos of it, taken around it while it stands on the printed sheet
/// with marks. The marks tell the size and where each photo was taken. The middle of the sheet is
/// the origin, Z goes up, and Y to the upper edge of the sheet. The base is flat at Z = 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Photos {
    /// The photos, in any order: from 6 to 200, best 20 to 40.
    pub files: Vec<FileReference>,
    /// Size of the smallest details, in mm. By default it follows from the error of the points.
    /// Larger values give a smoother surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_mm: Option<Dimension>,
    /// The box around the object. By default it is found. Give it to leave out something else on
    /// the sheet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<Range>,
}

/// A file with points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScanFile {
    /// The file.
    pub file: FileReference,
    /// Rotations about axes through the origin, one after another, to bring it roughly into its
    /// place. The rest is found by itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turn: Vec<Turn>,
    /// How far it is moved afterwards, in mm.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub at_mm: [Dimension; 3],
}

fn is_zero(vector: &[Dimension; 3]) -> bool {
    *vector == <[Dimension; 3]>::default()
}

/// How large the coordinates of a scan are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum ScanScale {
    /// How many mm a unit of the file is: 1000 for metres, 25.4 for inches.
    Unit(Dimension),
    /// Two points of the first file whose distance was measured on the real object.
    Distance {
        /// One point, in the units of the file.
        from: [Dimension; 3],
        /// The other point, in the units of the file.
        to: [Dimension; 3],
        /// The real distance between them, in mm.
        is_mm: Dimension,
    },
}

/// How well the surface of a scanned object is known. Places are in the coordinates of its recipe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScanSummary {
    /// Points in the files.
    pub points: usize,
    /// The part of the points that belong to nothing or are outside of the box, from 0 to 1.
    pub left_out: f64,
    /// Typical distance between neighbouring points, in mm.
    pub spacing_mm: f64,
    /// Typical distance of a point from the surface through its neighbours, in mm.
    pub noise_mm: f64,
    /// Size of the smallest details of the surface, in mm.
    pub detail_mm: f64,
    /// Half of the points are closer than this to the surface, in mm.
    pub usual_distance_mm: f64,
    /// 99 of 100 points are closer than this to the surface, in mm.
    pub largest_distance_mm: f64,
    /// How well each scan after the first one fits to those before it.
    pub alignments: Vec<ScanAlignment>,
    /// The part of the surface where nothing was measured, from 0 to 1. It is a guess.
    pub guessed: f64,
    /// The places where nothing was measured, at most 20, the largest first.
    pub gaps: Vec<ScanGap>,
    /// Only for photos: how good they were.
    pub photos: Option<PhotoSummary>,
}

/// How good the photos of an object were.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PhotoSummary {
    /// How many photos were used.
    pub used: usize,
    /// The photos that could not be used, and why.
    pub left_out: Vec<PhotoLeftOut>,
    /// Pairs of photos that were compared.
    pub pairs: usize,
    /// Typical distance of a measured point from the real surface, in mm, as an estimate from how
    /// far the photos disagree. It does not include a sheet that was printed in a wrong size.
    pub error_mm: f64,
    /// The part of the points that were not measured, but follow from the outlines of the object in
    /// the photos, from 0 to 1. This happens on plain and shiny surfaces. Hollows do not appear
    /// there, and `error_mm` does not apply.
    pub outlines: f64,
    /// How far the marks of the sheet usually are from where they should be in the photos, in
    /// pixels.
    pub marks_error_px: f64,
}

/// A photo that could not be used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PhotoLeftOut {
    /// Name of the file.
    pub file: String,
    /// What is wrong with it.
    pub reason: String,
}

/// How well a scan fits to the others.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScanAlignment {
    /// Name of the file.
    pub file: String,
    /// The part of its points that lie on the others, from 0 to 1.
    pub overlap: f64,
    /// Typical distance of these points from the surface of the others, in mm.
    pub error_mm: f64,
}

/// A place where nothing was measured.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ScanGap {
    /// Its area, in mm².
    pub area_mm2: f64,
    /// The smallest coordinates of its box, in mm.
    pub from_mm: [f64; 3],
    /// The largest coordinates of its box, in mm.
    pub to_mm: [f64; 3],
}

/// A file with points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Cloud {
    pub file: FileReference,
    pub content: Arc<[u8]>,
}

/// A scan with numbers instead of calculations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ScanRequest {
    pub files: Vec<PlacedFile>,
    pub unit: f64,
    pub detail: Option<f64>,
    pub within: Option<[[f64; 3]; 2]>,
    pub is_aligned: bool,
    /// The files are photos, and not points.
    pub are_photos: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PlacedFile {
    pub file: FileReference,
    /// Where the unit vectors go, and the movement.
    pub place: [[f64; 3]; 4],
}

/// What takes long.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    /// The surface of a scan or of photos.
    Scan,
    /// Making a surface smooth.
    Smooth,
    /// The steps of a part.
    Part,
    /// Reading a file with a model.
    File,
}

/// A surface that something has to calculate: that of a scan, or one that becomes smooth.
#[derive(Debug, Clone, PartialEq)]
pub struct ScanJob {
    request: SurfaceRequest,
    clouds: Vec<Arc<Cloud>>,
    kind: JobKind,
}

/// What has to be calculated.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
enum SurfaceRequest {
    Scan(ScanRequest),
    Smooth(SmoothRequest),
    Part(PartRequest),
    /// A file with a model, given its name.
    File(String),
}

/// A result from another instance of the program.
#[derive(Debug)]
pub(crate) enum ReadySurface {
    Scan(ReadyScan),
    Smooth(Smoothed),
    /// Also has the surfaces that were calculated for it.
    Part(Box<ReadyPart>, Vec<Vec<u8>>),
    File(ReadyFile),
}

/// The surface of a scan.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Scanned {
    pub request: ScanRequest,
    pub clouds: Vec<Arc<Cloud>>,
    pub solid: Solid,
    pub summary: ScanSummary,
}

/// What goes from one instance of the program to another.
#[derive(Serialize, Deserialize)]
pub(super) enum Packed {
    Scan {
        request: ScanRequest,
        form: PackedSolid,
        summary: ScanSummary,
    },
    Smooth(PackedSmooth),
    Part(PackedPart),
    File(FileReference, Vec<PackedObject>),
}

/// The result of a scan without its files.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ReadyScan {
    pub request: ScanRequest,
    pub solid: Solid,
    pub summary: ScanSummary,
}

pub(crate) fn vector([x, y, z]: [f64; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}

impl ScanJob {
    pub(crate) fn new(request: ScanRequest, clouds: Vec<Arc<Cloud>>) -> Self {
        Self {
            request: SurfaceRequest::Scan(request),
            clouds,
            kind: JobKind::Scan,
        }
    }

    pub(crate) fn smooth(request: SmoothRequest) -> Self {
        Self {
            request: SurfaceRequest::Smooth(request),
            clouds: Vec::new(),
            kind: JobKind::Smooth,
        }
    }

    pub(super) fn part(request: PartRequest, clouds: Vec<Arc<Cloud>>, is_measuring: bool) -> Self {
        Self {
            request: SurfaceRequest::Part(request),
            clouds,
            kind: if is_measuring {
                JobKind::Scan
            } else {
                JobKind::Part
            },
        }
    }

    pub(crate) fn file(name: &str, content: &[u8]) -> Self {
        let cloud = Cloud {
            file: FileReference::new(name, content),
            content: Arc::from(content),
        };
        Self {
            request: SurfaceRequest::File(name.to_owned()),
            clouds: vec![Arc::new(cloud)],
            kind: JobKind::File,
        }
    }

    /// What takes long, to tell the user.
    pub fn kind(&self) -> JobKind {
        self.kind
    }

    /// What has to be calculated, for [`scan_surface`] in another instance of the program.
    pub fn request(&self) -> Vec<u8> {
        // Numbers and names can always be written.
        postcard::to_allocvec(&self.request).unwrap_or_default()
    }

    /// The files, in the order in which [`scan_surface`] needs them.
    pub fn files(&self) -> Vec<Arc<[u8]>> {
        self.clouds
            .iter()
            .map(|cloud| Arc::clone(&cloud.content))
            .collect()
    }
}

/// Calculates the surface that [`ScanJob::request`] describes. The result is for
/// [`Session::add_scan`](crate::Session::add_scan).
pub fn scan_surface(
    request: &[u8],
    files: &[Arc<[u8]>],
    monitor: &dyn Monitor,
) -> Result<Vec<u8>, OperationError> {
    let request = postcard::from_bytes(request).map_err(|_| OperationError::DamagedScan)?;
    let tolerance = Tolerance::default();
    match request {
        SurfaceRequest::Scan(request) => calculate(request, files, &tolerance, monitor)?.pack(),
        SurfaceRequest::Smooth(request) => pack_smooth(&request.run(&tolerance)?),
        SurfaceRequest::Part(request) => {
            pack(&Packed::Part(request.run(files, &tolerance, monitor)?))
        }
        SurfaceRequest::File(name) => {
            let content = files.first().ok_or(OperationError::DamagedScan)?;
            let objects = crate::operations::read_model(&name, content, &tolerance)?;
            let objects = objects.iter().filter_map(PackedObject::new).collect();
            pack(&Packed::File(FileReference::new(&name, content), objects))
        }
    }
}

/// A smooth surface for [`Session::add_scan`](crate::Session::add_scan).
pub(crate) fn pack_smooth(smoothed: &Smoothed) -> Result<Vec<u8>, OperationError> {
    pack(&Packed::Smooth(smoothed.pack()))
}

pub(super) fn pack(packed: &Packed) -> Result<Vec<u8>, OperationError> {
    postcard::to_allocvec(packed).map_err(|_| OperationError::DamagedScan)
}

/// The surface of a scan as a message.
pub(crate) fn pack_scan(
    request: &ScanRequest,
    solid: &Solid,
    summary: &ScanSummary,
) -> Result<Vec<u8>, OperationError> {
    pack(&Packed::Scan {
        request: request.clone(),
        form: solid.pack(),
        summary: summary.clone(),
    })
}

pub(crate) fn calculate(
    request: ScanRequest,
    files: &[Arc<[u8]>],
    tolerance: &Tolerance,
    monitor: &dyn Monitor,
) -> Result<ReadyScan, OperationError> {
    if files.len() != request.files.len() {
        return Err(OperationError::DamagedScan);
    }
    let mut progress = |part: f64| {
        monitor.progress(part);
        if monitor.is_cancelled() {
            Err(Stopped)
        } else {
            Ok(())
        }
    };
    let (made, photos) = if request.are_photos {
        let (made, report) = from_photos(&request, files, tolerance, &mut progress)?;
        (made, Some(summary(&request, &report)))
    } else {
        (from_scans(&request, files, tolerance, &mut progress)?, None)
    };
    let report = made.report;
    let names = request.files.iter().skip(1);
    let alignments = names.zip(&report.alignments);
    let summary = ScanSummary {
        points: report.points,
        left_out: report.left_out,
        spacing_mm: report.spacing,
        noise_mm: report.noise,
        detail_mm: report.detail,
        usual_distance_mm: report.usual_distance,
        largest_distance_mm: report.largest_distance,
        alignments: alignments
            .map(|(file, alignment)| ScanAlignment {
                file: file.file.name.clone(),
                overlap: alignment.overlap,
                error_mm: alignment.error,
            })
            .collect(),
        guessed: report.guessed,
        gaps: report
            .gaps
            .iter()
            .map(|gap| ScanGap {
                area_mm2: gap.area,
                from_mm: coordinates(gap.bounds.min()),
                to_mm: coordinates(gap.bounds.max()),
            })
            .collect(),
        photos,
    };
    // Built from its triangles, as `unpack` does, so that both are the same.
    let triangles: Vec<_> = made.solid.mesh().corners().collect();
    Ok(ReadyScan {
        request,
        solid: Solid::from_triangles(&triangles, tolerance)?.solid,
        summary,
    })
}

type Progress<'a> = dyn FnMut(f64) -> Result<(), Stopped> + 'a;

fn box_of(request: &ScanRequest) -> Option<Bounds3> {
    let ends = request.within?;
    Bounds3::from_points(ends.map(|end| Point3::ORIGIN + vector(end)))
}

fn failed(error: ReconstructError) -> OperationError {
    match error {
        ReconstructError::Cancelled => OperationError::Cancelled,
        error => OperationError::Recipe {
            step: String::new(),
            error: RecipeError::Scan(error),
        },
    }
}

fn from_scans(
    request: &ScanRequest,
    files: &[Arc<[u8]>],
    tolerance: &Tolerance,
    progress: &mut Progress,
) -> Result<Reconstruction, OperationError> {
    let mut scans = Vec::with_capacity(files.len());
    for (content, file) in files.iter().zip(&request.files) {
        let cloud = import_cloud(content, &Limits::default())?;
        let [x_axis, y_axis, z_axis, translation] = file.place.map(vector);
        let place = Affine3 {
            x_axis,
            y_axis,
            z_axis,
            translation,
        };
        let unit = Vec3::new(1.0, 1.0, 1.0) * request.unit;
        scans.push(cloud.transformed(place * Affine3::scale(unit)));
    }
    let options = Options {
        detail: request.detail,
        within: box_of(request),
        is_aligned: request.is_aligned,
        without_cavities: false,
    };
    reconstruct(&scans, &options, tolerance, progress).map_err(failed)
}

fn from_photos(
    request: &ScanRequest,
    files: &[Arc<[u8]>],
    tolerance: &Tolerance,
    progress: &mut Progress,
) -> Result<(Reconstruction, PhotoReport), OperationError> {
    /// The part of the time that reading the files takes.
    const READING: f64 = 0.15;
    let mut photos = Vec::with_capacity(files.len());
    for (content, placed) in files.iter().zip(&request.files) {
        let done = photos.len() as f64 / files.len() as f64;
        progress(READING * done).map_err(|_| OperationError::Cancelled)?;
        let unreadable = |error: photo::PhotoError| OperationError::Photo {
            file: placed.file.name.clone(),
            error: error.to_string(),
        };
        let read = photo::read(content).map_err(unreadable)?;
        let (width, height) = (read.width, read.height);
        let photo = Photo::new(width, height, read.brightness, read.lens);
        let photo = photo.and_then(|photo| photo.with_colour(width, height, read.colour));
        photos.push(photo.ok_or_else(|| unreadable(photo::PhotoError::Unknown))?);
    }
    let options = PhotoOptions {
        detail: request.detail,
        within: box_of(request),
    };
    let mut progress = |part: f64| progress(READING + (1.0 - READING) * part);
    let made = reconstruct_photos(photos, &options, tolerance, &mut progress);
    made.map_err(|error| match error {
        PhotoError::Surface(error) => failed(error),
        error => OperationError::Recipe {
            step: String::new(),
            error: RecipeError::Photos(error),
        },
    })
}

fn summary(request: &ScanRequest, report: &PhotoReport) -> PhotoSummary {
    let mut errors = Vec::new();
    let mut left_out = Vec::new();
    for (file, photo) in request.files.iter().zip(&report.photos) {
        let reason = match photo {
            PhotoUse::Used(error) => {
                errors.push(*error);
                continue;
            }
            PhotoUse::TooFewMarks(found) => {
                format!("only {found} marks of the sheet were found in it")
            }
            PhotoUse::Unclear(error) => {
                format!(
                    "its marks are {error:.1} pixels from where they should be, so it is probably blurred"
                )
            }
        };
        left_out.push(PhotoLeftOut {
            file: file.file.name.clone(),
            reason,
        });
    }
    errors.sort_by(f64::total_cmp);
    PhotoSummary {
        used: errors.len(),
        left_out,
        pairs: report.pairs,
        error_mm: report.error,
        outlines: report.outlines,
        marks_error_px: errors.get(errors.len() / 2).copied().unwrap_or(0.0),
    }
}

fn coordinates(point: Point3) -> [f64; 3] {
    [point.x, point.y, point.z]
}

impl ReadyScan {
    pub fn pack(&self) -> Result<Vec<u8>, OperationError> {
        pack_scan(&self.request, &self.solid, &self.summary)
    }
}

impl ReadySurface {
    pub fn unpack(bytes: &[u8]) -> Result<Self, OperationError> {
        let packed = postcard::from_bytes(bytes).map_err(|_| OperationError::DamagedScan)?;
        Ok(match packed {
            Packed::Scan {
                request,
                form,
                summary,
            } => Self::Scan(ReadyScan {
                solid: unpack(form)?,
                request,
                summary,
            }),
            Packed::Smooth(packed) => Self::Smooth(packed.unpack()?),
            Packed::Part(packed) => {
                let (part, surfaces) = packed.unpack()?;
                Self::Part(Box::new(part), surfaces)
            }
            Packed::File(file, objects) => {
                let objects = objects.into_iter().map(PackedObject::unpack);
                let objects = objects.collect::<Result<_, _>>()?;
                Self::File(ReadyFile { file, objects })
            }
        })
    }
}
