//! Smooth surfaces, which take too long for a user interface. Something else can calculate them, in
//! the same way as the surfaces of scans.

use serde::{Deserialize, Serialize};
use slicerin_kernel::{Bounds3, PackedSolid, Point3, Solid, SolidError, Tolerance};

use super::away::unpack;
use super::scan::vector;
use crate::error::OperationError;
use crate::job::checksum;

/// The triangles of a solid, to send them somewhere else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Triangles {
    vertices: Vec<[f64; 3]>,
    triangles: Vec<[u32; 3]>,
}

impl Triangles {
    pub fn of(solid: &Solid) -> Self {
        let mesh = solid.mesh();
        Self {
            vertices: mesh.vertices().iter().map(|p| [p.x, p.y, p.z]).collect(),
            triangles: mesh.triangles().to_vec(),
        }
    }

    pub fn solid(&self, tolerance: &Tolerance) -> Result<Solid, OperationError> {
        let corner = |index: u32| self.vertices.get(index as usize).copied();
        let triangles = self.triangles.iter().map(|&[a, b, c]| {
            let corners = [corner(a)?, corner(b)?, corner(c)?];
            Some(corners.map(|corner| Point3::ORIGIN + vector(corner)))
        });
        let triangles: Option<Vec<_>> = triangles.collect();
        let triangles = triangles.ok_or(OperationError::DamagedScan)?;
        Ok(Solid::from_triangles(&triangles, tolerance)?.solid)
    }

    fn checksum(&self) -> u64 {
        let numbers = self.vertices.iter().flatten();
        let numbers = numbers.flat_map(|number| number.to_le_bytes());
        let corners = self.triangles.iter().flatten();
        let corners = corners.flat_map(|corner| corner.to_le_bytes());
        checksum(&numbers.chain(corners).collect::<Vec<_>>())
    }
}

/// A surface to make smooth.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SmoothRequest {
    form: Triangles,
    size: f64,
    sharp: f64,
    within: Option<[[f64; 3]; 2]>,
}

/// A request without its triangles, to recognise it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SmoothKey {
    checksum: u64,
    count: usize,
    size: f64,
    sharp: f64,
    within: Option<[[f64; 3]; 2]>,
}

/// A surface that was made smooth.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Smoothed {
    pub key: SmoothKey,
    pub solid: Solid,
}

/// The same for another instance of the program.
#[derive(Serialize, Deserialize)]
pub(crate) struct PackedSmooth {
    key: SmoothKey,
    form: PackedSolid,
}

impl SmoothRequest {
    pub fn new(solid: &Solid, size: f64, sharp: f64, within: Option<Bounds3>) -> Self {
        Self {
            form: Triangles::of(solid),
            size,
            sharp,
            within: within.map(|b| [b.min(), b.max()].map(|p| [p.x, p.y, p.z])),
        }
    }

    pub fn key(&self) -> SmoothKey {
        SmoothKey {
            checksum: self.form.checksum(),
            count: self.form.triangles.len(),
            size: self.size,
            sharp: self.sharp,
            within: self.within,
        }
    }

    pub fn run(&self, tolerance: &Tolerance) -> Result<Smoothed, OperationError> {
        let within = self
            .within
            .and_then(|ends| Bounds3::from_points(ends.map(|end| Point3::ORIGIN + vector(end))));
        let solid = self.form.solid(tolerance)?;
        let smooth = solid.smoothed(self.size, self.sharp, within, tolerance);
        let smooth = smooth.map_err(|error: SolidError| OperationError::Recipe {
            step: String::new(),
            error: error.into(),
        })?;
        Ok(Smoothed {
            key: self.key(),
            solid: smooth,
        })
    }
}

impl Smoothed {
    pub fn pack(&self) -> PackedSmooth {
        PackedSmooth {
            key: self.key.clone(),
            form: self.solid.pack(),
        }
    }
}

impl PackedSmooth {
    pub fn unpack(self) -> Result<Smoothed, OperationError> {
        Ok(Smoothed {
            solid: unpack(self.form)?,
            key: self.key,
        })
    }
}
