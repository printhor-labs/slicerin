//! Screw threads.

use std::f64::consts::TAU;

use super::swept_solid::{area, polygon};
use crate::geometry::{Solid, SolidError};
use crate::primitives::{Point3, Rotation2, Tolerance, Vec2};

/// A thread with the basic profile of ISO metric screws, around the Z axis from the XY plane
/// upwards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thread {
    /// The outer diameter, in mm: 8 for M8.
    pub diameter: f64,
    /// The rise of each turn, in mm.
    pub pitch: f64,
    /// Its length, in mm.
    pub length: f64,
    /// How far the whole surface is moved outwards, in mm. A screw that must turn in a printed
    /// hole needs a negative one, and what is removed to make the hole a positive one.
    pub clearance: f64,
    /// Whether it turns to the other side.
    pub is_left_handed: bool,
    /// Whether both ends are narrower, to start easily.
    pub has_lead_in: bool,
}

impl Thread {
    /// The usual pitch of a metric screw, in mm, that of the next smaller size in the table if it
    /// has no entry.
    ///
    /// # References
    ///
    /// - [ISO metric screw thread](https://en.wikipedia.org/wiki/ISO_metric_screw_thread#Preferred_sizes)
    pub fn coarse_pitch(diameter: f64) -> f64 {
        const PITCHES: [(f64, f64); 25] = [
            (1.0, 0.25),
            (1.6, 0.35),
            (2.0, 0.4),
            (2.5, 0.45),
            (3.0, 0.5),
            (4.0, 0.7),
            (5.0, 0.8),
            (6.0, 1.0),
            (8.0, 1.25),
            (10.0, 1.5),
            (12.0, 1.75),
            (14.0, 2.0),
            (16.0, 2.0),
            (18.0, 2.5),
            (20.0, 2.5),
            (22.0, 2.5),
            (24.0, 3.0),
            (27.0, 3.0),
            (30.0, 3.5),
            (33.0, 3.5),
            (36.0, 4.0),
            (42.0, 4.5),
            (48.0, 5.0),
            (56.0, 5.5),
            (64.0, 6.0),
        ];
        let smaller = PITCHES.iter().rev().find(|(size, _)| *size <= diameter);
        smaller.unwrap_or(&PITCHES[0]).1
    }
}

impl Solid {
    /// A screw thread with its core.
    ///
    /// The profile has flanks at 60° to each other. A sharp one would be `H = √3/2 · pitch` high.
    /// An eighth of that is cut off outside and a quarter inside, so its depth is `5/8 H`. The
    /// clearance moves the flanks along their normal.
    ///
    /// # References
    ///
    /// - [ISO metric screw thread](https://en.wikipedia.org/wiki/ISO_metric_screw_thread)
    /// - [Helicoid](https://en.wikipedia.org/wiki/Helicoid)
    pub fn thread(thread: &Thread, tolerance: &Tolerance) -> Result<Self, SolidError> {
        tolerance.validate()?;
        let Thread {
            pitch, clearance, ..
        } = *thread;
        let root_of_three = 3.0_f64.sqrt();
        let outer = thread.diameter / 2.0 + clearance;
        let inner = outer - 5.0 / 8.0 * root_of_three / 2.0 * pitch;
        // A flank moved along its normal: `c / cos 30°` along the axis at the same radius, and the
        // flat parts are `c` further out, where the flank is `c · tan 30°` narrower.
        let wider = clearance / root_of_three;
        let (crest, root) = (pitch / 16.0 + wider, pitch / 8.0 - wider);
        let is_valid = inner > 0.0 && crest > 0.0 && root > 0.0 && thread.length > tolerance.fit;
        if !is_valid {
            return Err(SolidError::Empty);
        }
        let strands = [
            (-crest, outer),
            (crest, outer),
            (pitch / 2.0 - root, inner),
            (pitch / 2.0 + root, inner),
        ];
        let most = 2.0 * libm::acos((1.0 - tolerance.fit / outer).max(0.0));
        let steps = (TAU / most).ceil().max(12.0) as usize;
        let turns = (thread.length / pitch).ceil() as usize + 4;
        if steps * turns * 8 > 2_000_000 {
            return Err(SolidError::TooFine);
        }
        let last = 4 * turns;
        let hand = if thread.is_left_handed { -1.0 } else { 1.0 };
        let point = |strand: usize, step: usize| {
            let (offset, radius) = strands[strand % 4];
            let turn = Rotation2::from_angle(TAU * (step % steps) as f64 / steps as f64);
            let place = turn.direction() * radius;
            // Two turns below the XY plane, so that both ends are cut.
            let turns = (strand / 4) as f64 - 2.0 + step as f64 / steps as f64;
            Point3::new(place.x, hand * place.y, pitch * turns + offset)
        };
        let mut surface = Vec::new();
        for step in 0..steps {
            for strand in 0..last {
                let (a, b) = (point(strand, step), point(strand, step + 1));
                let (c, d) = (point(strand + 1, step + 1), point(strand + 1, step));
                surface.extend([[a, b, c], [a, c, d]]);
            }
        }
        // Both ends are fans around a point of the axis.
        let axis = |z: f64| Point3::new(0.0, 0.0, z);
        let (bottom, top) = (axis(-1.5 * pitch), axis(pitch * (turns as f64 - 1.5)));
        for step in 0..steps {
            surface.push([bottom, point(0, step + 1), point(0, step)]);
            surface.push([top, point(last, step), point(last, step + 1)]);
        }
        for strand in 0..4 {
            surface.push([bottom, point(strand, 0), point(strand + 1, 0)]);
            let strand = last - 4 + strand;
            surface.push([top, point(strand + 1, steps), point(strand, steps)]);
        }
        if thread.is_left_handed {
            surface.iter_mut().for_each(|corners| corners.swap(1, 2));
        }
        let endless = Self::from_triangles(&surface, tolerance)?.solid;

        let wide = outer + pitch;
        let length = thread.length;
        let depth = (wide - inner).min(length / 2.0);
        let half = if thread.has_lead_in {
            vec![
                [0.0, 0.0],
                [wide - depth, 0.0],
                [wide, depth],
                [wide, length - depth],
                [wide - depth, length],
                [0.0, length],
            ]
        } else {
            vec![[0.0, 0.0], [wide, 0.0], [wide, length], [0.0, length]]
        };
        let half: Vec<Vec2> = half.into_iter().map(|[x, y]| Vec2::new(x, y)).collect();
        let limits = Self::revolution(&area(polygon(&half), tolerance)?, TAU, tolerance)?;
        endless.intersection(&limits, tolerance)
    }
}
