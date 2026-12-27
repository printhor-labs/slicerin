//! Where an object is, and how it is turned and scaled.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::settings::InvalidSetting;
use slicerin_kernel::{
    Affine3, Bounds2, Point2, Point3, Rotation3, Solid, SolidError, Tolerance, Vec2, Vec3,
};

/// How an object stands on the bed. It is scaled first, along its own axes, and then turned.
/// Its lowest point always touches the bed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Placement {
    /// From the middle of the bed to the middle of the box around the object, along X and Y,
    /// in mm.
    pub offset_mm: [f64; 2],
    /// The rotation as a quaternion: the real part, then the parts of i, j and k. Its length
    /// does not matter, but it cannot be zero.
    pub rotation: [f64; 4],
    /// Factors along X, Y and Z of the object.
    pub scale: [f64; 3],
}

impl Default for Placement {
    /// In the middle of the bed, as in its file.
    fn default() -> Self {
        Self {
            offset_mm: [0.0; 2],
            rotation: Rotation3::IDENTITY.quaternion(),
            scale: [1.0; 3],
        }
    }
}

impl Placement {
    /// The smallest and largest scale.
    pub const SCALES: [f64; 2] = [1e-3, 1e3];

    /// Whether nothing was changed.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The rotation, or `None` if the quaternion is zero or not finite.
    pub fn rotation(&self) -> Option<Rotation3> {
        Rotation3::from_quaternion(self.rotation)
    }

    /// Checks all values and returns all problems.
    pub fn validate(&self) -> Result<(), Vec<InvalidSetting>> {
        const FAR: f64 = 10_000.0;
        let length = self
            .rotation
            .iter()
            .fold(0.0_f64, |sum, part| sum + part.abs());
        let [smallest, largest] = Self::SCALES;
        let offsets = self
            .offset_mm
            .map(|value| ("placement.offset_mm", value, -FAR, FAR));
        let scales = self
            .scale
            .map(|value| ("placement.scale", value, smallest, largest));
        let rotation = [("placement.rotation", length, 1e-6, 1e6)];
        let checks = offsets.into_iter().chain(rotation).chain(scales);
        let wrong = checks.filter_map(|(name, value, min, max)| {
            // Written so that NaN is rejected too.
            let is_valid = value >= min && value <= max;
            (!is_valid).then_some(InvalidSetting {
                name,
                value,
                min,
                max,
            })
        });
        let wrong: Vec<_> = wrong.collect();
        if wrong.is_empty() { Ok(()) } else { Err(wrong) }
    }

    /// The solid, scaled and turned, or `None` if that changes nothing: then the original must be
    /// used, not even rounded.
    pub(crate) fn apply(
        &self,
        solid: &Solid,
        tolerance: &Tolerance,
    ) -> Result<Option<Solid>, SolidError> {
        let rotation = self.rotation().unwrap_or(Rotation3::IDENTITY);
        if rotation == Rotation3::IDENTITY && self.scale == [1.0; 3] {
            return Ok(None);
        }
        let [x, y, z] = self.scale;
        let transform = Affine3::rotation(rotation) * Affine3::scale(Vec3::new(x, y, z));
        solid.transformed(transform, tolerance).map(Some)
    }

    /// The same place after some quarter turns around the vertical. Without any, nothing changes, not even
    /// by rounding.
    pub(crate) fn turned(&self, quarters: u8) -> Self {
        let Some(rotation) = self.rotation().filter(|_| quarters > 0) else {
            return *self;
        };
        let quarter = std::f64::consts::FRAC_1_SQRT_2;
        let turn = match quarters % 4 {
            0 => return *self,
            1 => [quarter, 0.0, 0.0, quarter],
            2 => [0.0, 0.0, 0.0, 1.0],
            _ => [quarter, 0.0, 0.0, -quarter],
        };
        let turn = Rotation3::from_quaternion(turn).unwrap_or(Rotation3::IDENTITY);
        Self {
            rotation: (turn * rotation).quaternion(),
            ..*self
        }
    }

    /// The box that a solid, already scaled and turned, takes on the bed, seen from the middle
    /// of the bed.
    pub(crate) fn footprint(&self, solid: &Solid) -> Bounds2 {
        let (size, [x, y]) = (solid.bounds().size(), self.offset_mm);
        let half = Vec2::new(size.x, size.y) / 2.0;
        let center = Point2::new(x, y);
        Bounds2::from_point(center - half).union(Bounds2::from_point(center + half))
    }

    /// The point of the solid, already scaled and turned, that goes to the origin of a
    /// machine, so that the solid stands where it should.
    pub(crate) fn origin(&self, solid: &Solid, bed_width: f64, bed_depth: f64) -> Point3 {
        let (bounds, [x, y]) = (solid.bounds(), self.offset_mm);
        let center = bounds.center();
        Point3::new(
            center.x - bed_width / 2.0 - x,
            center.y - bed_depth / 2.0 - y,
            bounds.min().z,
        )
    }
}
