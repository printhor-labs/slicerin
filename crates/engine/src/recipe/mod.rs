//! How a part is made: named steps with named dimensions, which can be changed later.
//!
//! A list of steps was chosen over a tree of operations, because a person or an assistant can
//! refer to a step by its name and change only that one.
//!
//! # References
//!
//! - [Parametric design](https://en.wikipedia.org/wiki/Parametric_design)
//! - [Constructive solid geometry](https://en.wikipedia.org/wiki/Constructive_solid_geometry)

mod away;
mod build;
mod expression;
mod path;
mod scan;
mod smooth;
mod text;
mod texture;

pub(crate) use away::{ReadyFile, ReadyPart, request as request_part};
pub(crate) use build::{Materials, Workshop, chosen_lines, hole_seen};
pub use expression::{Dimension, DimensionError};
pub(crate) use scan::{Cloud, ReadyScan, ReadySurface, pack_scan, pack_smooth};
pub use scan::{
    JobKind, PhotoLeftOut, PhotoSummary, Photos, Scan, ScanAlignment, ScanFile, ScanGap, ScanJob,
    ScanScale, ScanSummary, scan_surface,
};
pub(crate) use smooth::Smoothed;

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How a part is made. The steps are done in order, each on the result of the previous ones.
///
/// Lengths are in mm and angles in radians. X points to the right, Y to the back and Z up. For
/// example, a plate with two holes whose distance can be changed later:
///
/// `{"parameters": {"distance": 30}, "steps": [
/// {"name": "plate", "do": {"add": {"shape": {"box": {"size_mm": [50, 20, 4]}}}}},
/// {"name": "holes", "do": {"remove": {"shape": {"cylinder": {"radius_mm": 2.2, "height_mm": 6}},
/// "at_mm": ["-distance / 2", 0, -1],
/// "repeat": [{"line": {"count": 2, "step_mm": ["distance", 0, 0]}}]}}}]}`
///
/// A shape that removes something should reach about 1 mm further than the part, as the holes do
/// here. Parts that are added should overlap a little, or share a face.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    /// Dimensions with a name, which calculations can use.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, Dimension>,
    /// The steps. The first one must add something.
    pub steps: Vec<Step>,
}

/// Something done to a part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Its name, which no other step has, such as `screw holes`.
    pub name: String,
    /// What it does.
    #[serde(rename = "do")]
    pub action: Action,
}

/// What a step does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Adds material.
    Add(Body),
    /// Removes material: holes, pockets, slots.
    Remove(Body),
    /// Keeps only what is also inside this.
    Intersect(Body),
    /// Keeps what is behind a plane, for example to divide a part in two.
    Cut {
        /// A point of the plane, in mm.
        #[serde(default)]
        at_mm: [Dimension; 3],
        /// The side that is removed is the one that this direction points to.
        normal: [Dimension; 3],
    },
    /// Grows with round edges, or shrinks if the distance is negative. Slow for parts with many
    /// curved faces.
    Offset {
        /// The distance, in mm.
        distance_mm: Dimension,
    },
    /// Leaves only a wall, with a closed cavity inside. To open it, remove or cut something
    /// afterwards.
    Hollow {
        /// Thickness of the wall, in mm.
        wall_mm: Dimension,
    },
    /// Replaces the inside by a light lattice. It takes long for large parts with small cells.
    Fill {
        /// The kind of lattice.
        lattice: LatticeName,
        /// Distance after which it repeats, in mm. About 5 to 15 for printed parts.
        cell_mm: Dimension,
        /// How much of the space it fills, between 0 and 1.
        density: Dimension,
        /// Thickness of a closed wall around it, in mm. Zero leaves the lattice open.
        #[serde(default)]
        wall_mm: Dimension,
    },
    /// Rounds edges: outer ones lose material, and inner ones are filled. Use `list_edges` to see
    /// which there are. Do this after the steps that make the form, because edges that do not exist
    /// yet cannot be round.
    Round {
        /// Which edges. By default all sharp ones.
        #[serde(default)]
        edges: Edges,
        /// The radius, in mm. The faces next to the edge must be wider than it.
        radius_mm: Dimension,
    },
    /// Cuts edges off flat, or fills them if they are inner ones. For printing, a chamfer at the
    /// bottom is better than a round edge.
    Chamfer {
        /// Which edges. By default all sharp ones.
        #[serde(default)]
        edges: Edges,
        /// How far from the edge it starts on both faces, in mm.
        distance_mm: Dimension,
    },
    /// Makes an uneven surface flat: bumps that rise above a plane are removed and hollows below it
    /// are filled, also engraved letters or shallow pockets. Deeper holes stay.
    Flatten {
        /// A point of the plane, in mm.
        at_mm: [Dimension; 3],
        /// The direction that the surface looks to, such as `[0, 0, 1]` for the top.
        normal: [Dimension; 3],
        /// How far from the plane something may be, above or below, to become flat, in mm.
        reach_mm: Dimension,
        /// Only change what lies in this box.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within: Option<Range>,
    },
    /// Removes details that lie entirely inside a box, with their edges: a hole, a boss, a
    /// letter. The flat faces around them are closed.
    Erase {
        /// The box. It must contain the whole detail, and at a hole through the part both ends.
        within: Range,
    },
    /// Fills a hole with material: a hole through the part, a pocket or a closed cavity. An opening, where
    /// some of the surface is missing, gets a cover. `list_holes` shows them.
    FillHole {
        /// A point on its wall or at its rim, in mm.
        at_mm: [Dimension; 3],
        /// Also removes the vertices that the filling leaves within flat areas and on straight edges, where nothing
        /// needs them. The form stays the same.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        simplify: bool,
    },
    /// Keeps only what would fill a hole, instead of the part: a plug or a lid that fits into it.
    KeepPlug {
        /// A point on the wall of the hole, in mm.
        at_mm: [Dimension; 3],
        /// The gap to the walls on each side, in mm. By default 0, an exact fit.
        #[serde(default)]
        clearance_mm: Dimension,
    },
    /// Repairs a surface with defects, such as that of a damaged file: turns triangles that look to the
    /// wrong side, removes loose and doubled ones, covers openings, unites bodies that overlap, and
    /// moves parts apart that only touch at an edge or a point.
    Repair {},
    /// Pushes or pulls a whole face: makes a part higher, a wall thicker, a pocket deeper or a hole
    /// wider. The faces next to it get longer or shorter. The face must be flat or exactly round;
    /// `flatten` makes a rough one flat first.
    MoveFace {
        /// The direction that a flat face looks to, out of the material, such as `[0, 0, 1]` for the
        /// top. The largest one that looks there moves. Leave it out for a round face.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        towards: Option<[Dimension; 3]>,
        /// Whether the farthest face in the direction moves, and not the largest: the top of the back
        /// of a chair, and not its seat. Tiny faces do not count, and it is an error if the part
        /// does not end there in a flat face.
        #[serde(default)]
        outermost: bool,
        /// Only faces that lie entirely in this box, such as the wall of one hole. Without `towards`
        /// it is needed, and the largest round face in it moves.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within: Option<Range>,
        /// How far, in mm: positive out of the material, negative into it. A hole becomes wider with
        /// a negative one, by twice as much in diameter.
        distance_mm: Dimension,
    },
    /// Improves the resolution of round surfaces, for example of a coarse model from a file:
    /// divides their triangles and moves the new points outwards to where the round surface should
    /// be. Flat faces and sharp edges stay.
    Refine {
        /// How close to the round form, in mm. Smaller values give more triangles.
        #[serde(default = "fine")]
        accuracy_mm: Dimension,
        /// Edges sharper than this angle, in radians, stay sharp. Raise it for very coarse
        /// models: a cylinder with 8 sides needs more than `"pi / 4"`.
        #[serde(default = "sharp")]
        sharp_rad: Dimension,
    },
    /// Makes a rough surface smooth, for example that of a scan, of photos or of an uneven model.
    /// Wide forms keep their size, and flat faces and long sharp edges stay.
    Smooth {
        /// Bumps and hollows narrower than about this disappear, in mm. Try 2 to 5; larger values
        /// also remove small details of the object.
        #[serde(default = "smooth_size")]
        size_mm: Dimension,
        /// Edges sharper than this angle, in radians, stay sharp.
        #[serde(default = "smooth_sharp")]
        sharp_rad: Dimension,
        /// Only change what lies in this box.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within: Option<Range>,
    },
    /// Uses fewer triangles, and loses details smaller than the error. Good for heavy models from
    /// scans.
    Simplify {
        /// How far the surface may move, in mm.
        error_mm: Dimension,
    },
    /// Adds a pattern to the surface, such as ribs for a better grip. Sharp edges stay.
    Texture {
        /// The pattern.
        pattern: TextureName,
        /// Distance after which it repeats, in mm. Lines narrower than 1 mm cannot be printed.
        size_mm: Dimension,
        /// Its height, in mm. A negative one goes into the material.
        depth_mm: Dimension,
        /// Which surfaces get it.
        on: TextureSide,
        /// Only change what lies in this box.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        within: Option<Range>,
    },
    /// Turns the part more and more along an axis, like a wrung cloth.
    Twist {
        /// Where it starts, in mm. What lies before stays as it is.
        #[serde(default)]
        at_mm: [Dimension; 3],
        /// The axis. By default Z.
        #[serde(default = "upwards")]
        axis: [Dimension; 3],
        /// How much it is turned at the far end of the part, in radians.
        angle_rad: Dimension,
    },
    /// Makes the part narrower or wider along an axis.
    Taper {
        /// Where it starts, in mm. What lies before stays as it is.
        #[serde(default)]
        at_mm: [Dimension; 3],
        /// The axis. By default Z.
        #[serde(default = "upwards")]
        axis: [Dimension; 3],
        /// Its size across the axis at the far end of the part, compared with before: 0.5 for half.
        end_scale: Dimension,
    },
    /// Bends the part, which should be long and thin along the axis.
    Bend {
        /// Where it starts, in mm. What lies before stays as it is. The line through it along
        /// the axis keeps its length.
        #[serde(default)]
        at_mm: [Dimension; 3],
        /// The axis before bending. By default Z.
        #[serde(default = "upwards")]
        axis: [Dimension; 3],
        /// The direction that it bends to.
        towards: [Dimension; 3],
        /// The angle between both ends, in radians.
        angle_rad: Dimension,
    },
}

/// Which edges of a part. All conditions must hold. An edge that goes around, such as the rim of
/// a hole, counts as one.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Edges {
    /// Outer or inner ones.
    #[serde(default)]
    pub kind: EdgeName,
    /// Only those that lie entirely in this box. The edges of the top of a part that is 10 mm high
    /// have `from_mm: [-1000, -1000, 10]` and `to_mm: [1000, 1000, 10]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<Range>,
    /// Only straight ones in this direction, such as `[0, 0, 1]` for the vertical ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub along: Option<[Dimension; 3]>,
    /// Only those at the border of the surface at a place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<Border>,
}

/// The border of a continuous surface, which ends at sharp edges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Border {
    /// A point on the surface, in mm. If the surface has several borders, such as that around a hole,
    /// the nearest one counts.
    pub at_mm: [Dimension; 3],
    /// Whether all borders of the surface count.
    #[serde(default)]
    pub whole: bool,
    /// Whether the faces that go around the part there count as one surface, such as the four sides of a
    /// box. They cross the edge nearest to `at_mm`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ring: bool,
    /// Edges sharper than this angle, in radians, end the surface. By default 0.6.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sharp_rad: Option<Dimension>,
}

/// The kinds of edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EdgeName {
    /// All.
    #[default]
    Any,
    /// Those that stick out, like the edges of a box.
    Outer,
    /// Those in a corner, like that between a wall and a floor.
    Inner,
}

/// A box along the axes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Range {
    /// Its smallest coordinates, in mm.
    pub from_mm: [Dimension; 3],
    /// Its largest coordinates, in mm.
    pub to_mm: [Dimension; 3],
}

/// The kinds of patterns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextureName {
    /// Smooth waves whose ridges run upwards, or along the axis.
    Ribs,
    /// Small pyramids, as on the handles of tools.
    Diamonds,
    /// Round bumps in rows.
    Bumps,
    /// Irregular, like stone. Hides the layers of a print.
    Rough,
}

/// Which surfaces get a pattern.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum TextureSide {
    /// Those that look to a direction, within 45°.
    Facing {
        /// The direction, such as `[0, 0, 1]` for the top.
        normal: [Dimension; 3],
    },
    /// The outside around an axis, for handles and knobs.
    Around {
        /// The axis. By default Z.
        #[serde(default = "upwards")]
        axis: [Dimension; 3],
        /// A point of the axis, in mm. By default the origin.
        #[serde(default)]
        center_mm: [Dimension; 3],
    },
}

fn fine() -> Dimension {
    Dimension::Number(0.02)
}

fn smooth_size() -> Dimension {
    Dimension::Number(3.0)
}

fn smooth_sharp() -> Dimension {
    Dimension::Number(1.0)
}

fn sharp() -> Dimension {
    Dimension::Number(SHARP)
}

/// The angle from which an edge counts as sharp, in radians: about 34°.
pub(crate) const SHARP: f64 = 0.6;

/// The kinds of lattices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LatticeName {
    /// Smooth channels in all directions. Prints without supports.
    Gyroid,
    /// Straight channels along the three axes.
    Primitive,
}

/// A shape and where it is. It is turned first, then moved, and then repeated.
///
/// With `on` it stands on a face of the part that the steps before have made. To extrude something
/// from a face, add a shape on it; to cut into the face, remove one. For example, a peg of 10 mm on
/// the front: `{"add": {"shape": {"cylinder": {"radius_mm": 3, "height_mm": 10}}, "on":
/// [{"towards": [0, -1, 0]}]}}`, and a hole of 5 mm into it: `{"remove": {"shape": {"cylinder":
/// {"radius_mm": 2, "height_mm": 6}}, "at_mm": [0, 0, -5], "on": [{"towards": [0, -1, 0]}]}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Body {
    /// The shape.
    pub shape: Shape,
    /// Rotations about axes through the origin, one after another.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turn: Vec<Turn>,
    /// How far it is moved, in mm.
    #[serde(default)]
    pub at_mm: [Dimension; 3],
    /// Copies. If there are several, each repeats what the previous ones made.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repeat: Vec<Repeat>,
    /// Faces of the part to stand on, with one copy on each. Then the coordinates of everything
    /// else here are those of the face: the origin is its middle, X is to the right for someone who
    /// looks at it from outside, Y is up (to the back on a horizontal face) and Z points out of
    /// the material.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on: Vec<Face>,
}

/// A face of a part: the largest one that looks in a direction. It may be rough or a little round.
/// `list_faces` shows them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Face {
    /// The direction that it looks to, out of the material, such as `[1, 0, 0]` for the right side.
    pub towards: [Dimension; 3],
    /// Only look for it in this box, to choose a smaller one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub within: Option<Range>,
}

/// A rotation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    /// The axis. Its length does not matter.
    pub axis: [Dimension; 3],
    /// The angle, in radians, such as `"pi / 2"`. Seen from the tip of the axis, a positive one
    /// is counter-clockwise.
    pub angle_rad: Dimension,
}

/// Copies of a shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Repeat {
    /// In a row.
    Line {
        /// How many there are, with the first one.
        count: Dimension,
        /// From each one to the next, in mm.
        step_mm: [Dimension; 3],
    },
    /// Around an axis.
    Circle {
        /// How many there are, with the first one.
        count: Dimension,
        /// The axis. By default Z.
        #[serde(default = "upwards")]
        axis: [Dimension; 3],
        /// A point of the axis, in mm. By default the origin.
        #[serde(default)]
        center_mm: [Dimension; 3],
        /// From each one to the next, in radians. By default they fill a turn evenly.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_rad: Option<Dimension>,
    },
    /// One more on the other side of a plane.
    Mirror {
        /// The direction that is reversed.
        normal: [Dimension; 3],
        /// A point of the plane, in mm. By default the origin.
        #[serde(default)]
        center_mm: [Dimension; 3],
    },
}

fn upwards() -> [Dimension; 3] {
    [0.0, 0.0, 1.0].map(Dimension::Number)
}

/// A shape. All but `model`, `scan` and `part` stand on the plane Z = 0 with their middle at X = Y
/// = 0, except for `sphere` and `torus`, whose middle is the origin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Shape {
    /// A box.
    Box {
        /// Size along X, Y and Z, in mm.
        size_mm: [Dimension; 3],
    },
    /// A cylinder along Z.
    Cylinder {
        /// Its radius, in mm: half of the diameter.
        radius_mm: Dimension,
        /// Its height, in mm.
        height_mm: Dimension,
    },
    /// A cone along Z, or a part of one.
    Cone {
        /// Radius at the bottom, in mm. It may be zero.
        bottom_radius_mm: Dimension,
        /// Radius at the top, in mm. It may be zero.
        top_radius_mm: Dimension,
        /// Its height, in mm.
        height_mm: Dimension,
    },
    /// A ball.
    Sphere {
        /// Its radius, in mm.
        radius_mm: Dimension,
    },
    /// A ring around Z.
    Torus {
        /// From the axis to the middle of the tube, in mm.
        radius_mm: Dimension,
        /// Radius of the tube, in mm.
        tube_radius_mm: Dimension,
    },
    /// An outline on the XY plane, extended upwards. It makes profiles, plates and brackets.
    Extrusion {
        /// The outline.
        outline: Outline,
        /// Its height, in mm.
        height_mm: Dimension,
    },
    /// An outline turned about Z, as on a lathe. X of the outline is the distance from the axis
    /// and Y the height. Only what has a positive X counts.
    Revolution {
        /// The outline.
        outline: Outline,
        /// The angle, in radians. By default a full turn.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        angle_rad: Option<Dimension>,
    },
    /// An outline that moves along a path: pipes, handles, frames, springs, cables. The origin of
    /// the outline follows the path, and the outline stays perpendicular to it. Y of the outline
    /// points up. Where the path starts upwards, X and Y of the outline are those of the part.
    Sweep {
        /// The outline.
        outline: Outline,
        /// The path. If it ends where it starts, the shape is a closed ring.
        path: Path,
        /// How much the outline turns about the path until the end, in radians.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        twist_rad: Option<Dimension>,
        /// Size of the outline at the end, compared with the start. By default 1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_scale: Option<Dimension>,
    },
    /// A metric screw thread along Z with its core. Add it for a screw, or remove it to make a
    /// threaded hole. Printed threads work well from about M6 on.
    Thread {
        /// The outer diameter, in mm: 8 for M8.
        diameter_mm: Dimension,
        /// Its length, in mm.
        length_mm: Dimension,
        /// The rise of each turn, in mm. By default the usual one for the diameter.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pitch_mm: Option<Dimension>,
        /// How far the whole surface is moved outwards, in mm. For printing, about 0.15 for a hole
        /// and -0.1 for a screw, so that both fit.
        #[serde(default)]
        clearance_mm: Dimension,
        /// Whether it turns to the other side.
        #[serde(default)]
        left_handed: bool,
        /// Whether both ends are narrower, so that a nut goes on easily. For a hole, leave it out
        /// and remove a cone at its mouth instead.
        #[serde(default)]
        lead_in: bool,
    },
    /// The outline of the flat face that it stands on, with its holes, as a body: a lid, a rim, or
    /// the same form longer. It needs `on`, whose box, if there is one, must contain the whole face.
    FaceOutline {
        /// How much wider than the face it is on all sides, in mm. Negative for narrower.
        #[serde(default)]
        margin_mm: Dimension,
        /// Its height out of the material, in mm. A negative one goes into it, to remove a pocket
        /// with the form of the face.
        height_mm: Dimension,
    },
    /// The surface through measured points, from PLY or XYZ files that were imported.
    Scan(Scan),
    /// The surface of an object from photos of it on the printed sheet that `make_photo_sheet`
    /// returns.
    Photos(Photos),
    /// An object of a file, in its own coordinates. `get_recipe` returns this for an object that
    /// was imported.
    Model(ModelReference),
    /// Another part, with its own parameters.
    Part {
        /// How it is made.
        recipe: Box<Recipe>,
        /// Factors along X, Y and Z.
        #[serde(default = "unscaled", skip_serializing_if = "is_unscaled")]
        scale: [f64; 3],
    },
}

fn unscaled() -> [f64; 3] {
    [1.0; 3]
}

fn is_unscaled(scale: &[f64; 3]) -> bool {
    *scale == unscaled()
}

/// A closed line on a plane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Outline {
    /// A rectangle around the origin. With a corner radius of half its shorter side it is a slot.
    Rectangle {
        /// Size along X, in mm.
        width_mm: Dimension,
        /// Size along Y, in mm.
        depth_mm: Dimension,
        /// Radius of its corners, in mm.
        #[serde(default)]
        corner_radius_mm: Dimension,
    },
    /// A circle around the origin.
    Circle {
        /// Its radius, in mm.
        radius_mm: Dimension,
    },
    /// A polygon with equal sides around the origin. Its first corner is on the X axis.
    RegularPolygon {
        /// Number of sides, such as 6 for a nut.
        sides: Dimension,
        /// From the origin to the corners, in mm. A hexagon that is `s` wide between two sides
        /// has `s / sqrt(3)`.
        radius_mm: Dimension,
    },
    /// Straight lines between points. The last one is connected with the first one.
    Polygon {
        /// The corners, in order, in mm.
        points_mm: Vec<[Dimension; 2]>,
    },
    /// Lines, arcs and curves one after another. If it does not end where it starts, a straight
    /// line closes it.
    Path {
        /// Where it starts, in mm.
        start_mm: [Dimension; 2],
        /// Its pieces.
        pieces: Vec<Piece>,
    },
    /// Letters around the origin, which read from left to right along X. Extrude them, then add
    /// them for raised letters or remove them for engraved ones.
    Text {
        /// The text. `\n` starts another line.
        text: String,
        /// Height of the capital letters, in mm. At least 5 for a legible print.
        height_mm: Dimension,
        /// How much all lines are thickened on each side, in mm. The strokes are about a tenth of
        /// the height wide, and should be at least 0.8 mm wide for printing.
        #[serde(default)]
        bolder_mm: Dimension,
        /// The font.
        #[serde(default)]
        font: FontName,
    },
}

/// The fonts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FontName {
    /// Slender letters without serifs.
    #[default]
    Sans,
    /// Stronger letters that are all equally wide.
    Mono,
}

/// A line in space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Path {
    /// Where it starts, in mm.
    pub start_mm: [Dimension; 3],
    /// Its pieces. Between straight ones there is a sharp corner, so put an arc there for a bend.
    pub pieces: Vec<PathPiece>,
}

/// A piece of a line in space. It starts where the previous one ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum PathPiece {
    /// A straight line.
    Line {
        /// Its end, in mm.
        to_mm: [Dimension; 3],
    },
    /// An arc of a circle.
    Arc {
        /// A point of the arc, in mm.
        through_mm: [Dimension; 3],
        /// Its end, in mm.
        to_mm: [Dimension; 3],
    },
    /// A cubic Bézier curve.
    Curve {
        /// The point that it leaves its start towards, in mm.
        from_control_mm: [Dimension; 3],
        /// The point that it reaches its end from, in mm.
        to_control_mm: [Dimension; 3],
        /// Its end, in mm.
        to_mm: [Dimension; 3],
    },
    /// Turns around a vertical axis while it rises, as a spring does.
    Helix {
        /// X and Y of the axis, in mm. The radius is its distance to where this piece starts.
        center_mm: [Dimension; 2],
        /// The number of turns, also parts of them. Counter-clockwise from above, or clockwise if
        /// negative.
        turns: Dimension,
        /// How much each turn rises, in mm.
        pitch_mm: Dimension,
    },
}

/// A piece of an outline. It starts where the previous one ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Piece {
    /// A straight line.
    Line {
        /// Its end, in mm.
        to_mm: [Dimension; 2],
    },
    /// An arc of a circle.
    Arc {
        /// A point of the arc, in mm.
        through_mm: [Dimension; 2],
        /// Its end, in mm.
        to_mm: [Dimension; 2],
    },
    /// A cubic Bézier curve.
    Curve {
        /// The point that it leaves its start towards, in mm.
        from_control_mm: [Dimension; 2],
        /// The point that it reaches its end from, in mm.
        to_control_mm: [Dimension; 2],
        /// Its end, in mm.
        to_mm: [Dimension; 2],
    },
}

/// An object of a file, with enough to recognise the file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelReference {
    /// The file.
    pub file: FileReference,
    /// Position of the object in the file, counted from zero.
    #[serde(default)]
    pub item: u32,
}

/// A file, without folders.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileReference {
    /// Its name.
    pub name: String,
    /// Its size, in bytes.
    pub size: u64,
    /// FNV-1a hash of its content, with 16 hexadecimal digits.
    pub checksum: String,
}

impl FileReference {
    /// A reference to a file with some content.
    pub fn new(name: &str, content: &[u8]) -> Self {
        Self {
            name: name.to_owned(),
            size: content.len() as u64,
            checksum: format!("{:016x}", crate::job::checksum(content)),
        }
    }
}

impl Recipe {
    /// The recipe of an object as it is in its file.
    pub(crate) fn of_model(model: ModelReference) -> Self {
        Self {
            parameters: BTreeMap::new(),
            steps: vec![Step {
                name: "model".to_owned(),
                action: Action::Add(Shape::Model(model).into()),
            }],
        }
    }

    /// The recipe of an object that was measured.
    pub(crate) fn of_scan(shape: Shape) -> Self {
        let name = if matches!(shape, Shape::Photos(_)) {
            "photos"
        } else {
            "scan"
        };
        Self {
            parameters: BTreeMap::new(),
            steps: vec![Step {
                name: name.to_owned(),
                action: Action::Add(shape.into()),
            }],
        }
    }

    /// Whether it has a step that makes a surface smooth, also inside of parts.
    pub(crate) fn is_smoothed(&self) -> bool {
        self.steps.iter().any(|step| match &step.action {
            Action::Smooth { .. } => true,
            Action::Add(body) | Action::Remove(body) | Action::Intersect(body) => {
                matches!(&body.shape, Shape::Part { recipe, .. } if recipe.is_smoothed())
            }
            _ => false,
        })
    }

    /// Calls `visit` for each file with points that it uses.
    pub(crate) fn for_each_cloud<'a>(&'a self, visit: &mut impl FnMut(&'a FileReference)) {
        for step in &self.steps {
            if let Action::Add(body) | Action::Remove(body) | Action::Intersect(body) = &step.action
            {
                match &body.shape {
                    Shape::Scan(scan) => scan.files.iter().for_each(|file| visit(&file.file)),
                    Shape::Photos(photos) => photos.files.iter().for_each(&mut *visit),
                    Shape::Part { recipe, .. } => recipe.for_each_cloud(visit),
                    _ => {}
                }
            }
        }
    }

    /// Calls `visit` for each model that it uses.
    pub(crate) fn for_each_model<'a>(&'a self, visit: &mut impl FnMut(&'a ModelReference)) {
        for step in &self.steps {
            if let Action::Add(body) | Action::Remove(body) | Action::Intersect(body) = &step.action
            {
                match &body.shape {
                    Shape::Model(model) => visit(model),
                    Shape::Part { recipe, .. } => recipe.for_each_model(visit),
                    _ => {}
                }
            }
        }
    }
}

impl From<Shape> for Body {
    fn from(shape: Shape) -> Self {
        Self {
            shape,
            turn: Vec::new(),
            at_mm: Default::default(),
            repeat: Vec::new(),
            on: Vec::new(),
        }
    }
}
