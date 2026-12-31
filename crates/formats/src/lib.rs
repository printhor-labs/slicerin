//! File formats: bytes in, [`Model`] out.
//!
//! Files come from anywhere, so every reader treats them as untrusted: it never panics,
//! checks the size before using memory, and says where the problem is.

pub mod archive;
pub mod drawing;
pub mod dxf;
pub mod photo;
pub mod ply;
pub mod stl;
pub mod svg;
pub mod three_mf;
pub mod xyz;

use slicerin_kernel::{Model, PointCloud, Repairs, Solid, SolidError, Tolerance};
use thiserror::Error;

/// How much a file may contain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Largest number of triangles.
    pub max_triangles: usize,
    /// Largest number of points of a scan.
    pub max_points: usize,
}

impl Default for Limits {
    /// Ten million triangles, which is a binary STL of 500 MB. They need about 2 GB of
    /// memory while they are read, half of what a wasm program can use. Twenty million points
    /// with normals need about 1 GB.
    fn default() -> Self {
        Self {
            max_triangles: 10_000_000,
            max_points: 20_000_000,
        }
    }
}

/// A model that was read from a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    /// The model.
    pub model: Model,
    /// What had to be changed.
    pub repairs: Repairs,
}

/// Why a file cannot be used.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum ImportError {
    /// The file is not a valid STL.
    #[error("cannot read the STL file: {0}")]
    Stl(#[from] stl::StlError),
    /// The file is not a valid 3MF.
    #[error("cannot read the 3MF file: {0}")]
    ThreeMf(#[from] three_mf::ThreeMfError),
    /// The file is not a valid PLY.
    #[error("cannot read the PLY file: {0}")]
    Ply(#[from] ply::PlyError),
    /// The file is not a list of points.
    #[error("cannot read the file as a list of points: {0}")]
    Xyz(#[from] xyz::XyzError),
    /// The file is not a valid SVG.
    #[error("cannot read the SVG file: {0}")]
    Svg(#[from] svg::SvgError),
    /// The file is not a valid DXF.
    #[error("cannot read the DXF file: {0}")]
    Dxf(#[from] dxf::DxfError),
    /// Its content is not a solid.
    #[error("cannot build a solid: {0}")]
    Solid(#[from] SolidError),
}

/// Reads an STL file as a solid. STL has no units; millimetres are assumed.
///
/// See [`stl::read`] and [`Solid::from_triangles`].
///
/// # References
///
/// - [STL](https://en.wikipedia.org/wiki/STL_(file_format))
pub fn import_stl(
    bytes: &[u8],
    limits: &Limits,
    tolerance: &Tolerance,
) -> Result<Imported, ImportError> {
    let triangles = stl::read(bytes, limits)?;
    let assembled = Solid::from_triangles(&triangles, tolerance)?;
    Ok(Imported {
        model: assembled.solid.into(),
        repairs: assembled.repairs,
    })
}

/// One of the models of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct NamedModel {
    /// Its name in the file. It may be empty.
    pub name: String,
    /// The model, where the file places it.
    pub imported: Imported,
}

/// Reads the objects of a 3MF file as solids, in millimetres.
///
/// See [`three_mf::read`] and [`Solid::from_triangles`].
///
/// # References
///
/// - [3D Manufacturing Format](https://en.wikipedia.org/wiki/3D_Manufacturing_Format)
pub fn import_3mf(
    bytes: &[u8],
    limits: &Limits,
    tolerance: &Tolerance,
) -> Result<Vec<NamedModel>, ImportError> {
    let items = three_mf::read(bytes, limits)?.into_iter();
    let models = items.map(|three_mf::Item { name, triangles }| {
        let assembled = Solid::from_triangles(&triangles, tolerance)?;
        Ok(NamedModel {
            name,
            imported: Imported {
                model: assembled.solid.into(),
                repairs: assembled.repairs,
            },
        })
    });
    models.collect()
}

/// Reads a PLY file with faces as a solid, in millimetres, or returns nothing if it only has
/// points. Those are for [`import_cloud`].
///
/// # References
///
/// - [PLY](https://en.wikipedia.org/wiki/PLY_(file_format))
pub fn import_ply(
    bytes: &[u8],
    limits: &Limits,
    tolerance: &Tolerance,
) -> Result<Option<Imported>, ImportError> {
    let file = ply::read(bytes, limits)?;
    if file.triangles.is_empty() {
        return Ok(None);
    }
    let points = &file.cloud.points;
    let corners = file.triangles.iter();
    let corners = corners.map(|corners| corners.map(|corner| points[corner as usize]));
    let triangles: Vec<_> = corners.collect();
    let assembled = Solid::from_triangles(&triangles, tolerance)?;
    Ok(Some(Imported {
        model: assembled.solid.into(),
        repairs: assembled.repairs,
    }))
}

/// Reads the points of a PLY or XYZ file. Its content decides which one it is. The unit is taken to
/// be the millimetre. Of a PLY file with faces, only the vertices are used.
///
/// See [`ply::read`] and [`xyz::read`].
///
/// # References
///
/// - [PLY](https://en.wikipedia.org/wiki/PLY_(file_format))
/// - [Point cloud](https://en.wikipedia.org/wiki/Point_cloud)
pub fn import_cloud(bytes: &[u8], limits: &Limits) -> Result<PointCloud, ImportError> {
    if ply::is_ply(bytes) {
        Ok(ply::read(bytes, limits)?.cloud)
    } else {
        Ok(xyz::read(bytes, limits)?)
    }
}

/// Reads the lines of an SVG or DXF file, in mm. Its content decides which one it is.
///
/// See [`svg::read`] and [`dxf::read`].
///
/// # References
///
/// - [SVG](https://en.wikipedia.org/wiki/SVG)
/// - [AutoCAD DXF](https://en.wikipedia.org/wiki/AutoCAD_DXF)
pub fn import_drawing(bytes: &[u8]) -> Result<drawing::Drawing, ImportError> {
    if svg::is_svg(bytes) {
        Ok(svg::read(bytes)?)
    } else {
        Ok(dxf::read(bytes)?)
    }
}

/// The examples of the README are tests too.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
