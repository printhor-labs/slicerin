//! Whether supports hold something up, measured on the beads that the preview shows and not on what the planner says.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use std::collections::HashMap;

use serde_json::json;
#[cfg(not(target_arch = "wasm32"))]
use slicerin_engine::{Bytes, ImportModel};
use slicerin_engine::{
    ChangeSettings, CreateObject, LayerShape, ObjectId, PlanObjects, Preview, Role, Session,
    Settings, SupportStyle,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

/// A piece of a bead that is almost a point.
#[derive(Debug, Clone, Copy)]
struct Bit {
    at: [f64; 2],
    bottom: f64,
    top: f64,
    width: f64,
    is_support: bool,
    /// Whether it is a wall over the air or a bridge. Inside of a part, lines may cross the holes of the infill.
    hangs: bool,
    /// Which connected bead it belongs to.
    bead: usize,
}

/// Side of the squares that make the search quick, in mm.
const CELL: f64 = 1.0;
/// Distance between the bits of a bead, in mm.
const STEP: f64 = 0.3;

struct Bits {
    all: Vec<Bit>,
    cells: HashMap<[i32; 2], Vec<usize>>,
    beads: usize,
}

fn cell(at: [f64; 2]) -> [i32; 2] {
    at.map(|x| (x / CELL).floor() as i32)
}

impl Bits {
    fn new(preview: &Preview) -> Self {
        let travels = Preview::ROLES.len();
        let mut bits = Self {
            all: Vec::new(),
            cells: HashMap::new(),
            beads: 0,
        };
        let mut last: Option<([f64; 3], usize)> = None;
        for piece in preview.pieces.as_chunks::<{ Preview::STRIDE }>().0.iter() {
            let piece: Vec<f64> = piece.iter().copied().map(f64::from).collect();
            let (width, height, kind) = (piece[6], piece[7], piece[9] as usize);
            if kind >= travels || height <= 0.0 {
                last = None;
                continue;
            }
            let (from, to) = (
                [piece[0], piece[1], piece[2]],
                [piece[3], piece[4], piece[5]],
            );
            if last != Some((from, kind)) {
                bits.beads += 1;
            }
            last = Some((to, kind));
            let length = libm::hypot(to[0] - from[0], to[1] - from[1]);
            let count = (length / STEP).ceil().max(1.0);
            for index in 0..count as usize {
                let share = (index as f64 + 0.5) / count;
                let place = [0, 1, 2].map(|axis| from[axis] + share * (to[axis] - from[axis]));
                let at = [place[0], place[1]];
                bits.cells.entry(cell(at)).or_default().push(bits.all.len());
                bits.all.push(Bit {
                    at,
                    bottom: place[2] - height,
                    top: place[2],
                    width,
                    is_support: Preview::ROLES[kind] == Role::Support,
                    hangs: matches!(Preview::ROLES[kind], Role::Overhang | Role::Bridge),
                    bead: bits.beads - 1,
                });
            }
        }
        bits
    }

    /// Whether something ends right below a bit, with at most this much air, and its bead is at most `reach` beyond
    /// that of the bit.
    fn is_held(&self, bit: &Bit, air: f64, reach: f64, by: impl Fn(&Bit) -> bool) -> bool {
        let [x, y] = cell(bit.at);
        let far = ((reach + 1.0) / CELL).ceil() as i32;
        let mut cells = (x - far..=x + far).flat_map(|x| (y - far..=y + far).map(move |y| [x, y]));
        cells.any(|cell| {
            let near = self.cells.get(&cell).into_iter().flatten();
            near.map(|&index| &self.all[index]).any(|other| {
                let gap = bit.bottom - other.top;
                let distance = libm::hypot(bit.at[0] - other.at[0], bit.at[1] - other.at[1]);
                (-0.02..=air + 0.02).contains(&gap)
                    && distance <= (bit.width + other.width) / 2.0 + reach + STEP / 2.0
                    && by(other)
            })
        })
    }
}

impl Bits {
    /// The air between a bit and the lowest one above it that overlaps with it, in mm.
    fn air_above(&self, bit: &Bit, reach: f64, is_support: bool) -> Option<f64> {
        let [x, y] = cell(bit.at);
        let cells = (x - 1..=x + 1).flat_map(|x| (y - 1..=y + 1).map(move |y| [x, y]));
        let near = cells.filter_map(|cell| self.cells.get(&cell)).flatten();
        let gaps = near.map(|&index| &self.all[index]).filter_map(|other| {
            let distance = libm::hypot(bit.at[0] - other.at[0], bit.at[1] - other.at[1]);
            let gap = other.bottom - bit.top;
            let is_near = distance <= (bit.width + other.width) / 2.0 + reach;
            (other.is_support == is_support && gap > -0.02 && is_near).then_some(gap)
        });
        gaps.min_by(f64::total_cmp)
    }
}

/// What was measured.
#[derive(Debug)]
struct Held {
    /// The part of the beads over the air that has a support right below, at most a gap away.
    share: f64,
    /// The number of bits over the air.
    over_air: usize,
    /// The number of beads of supports that nothing at all is below, and of all.
    floating: usize,
    supports: usize,
    /// The part of the beads of supports that is more than 2 mm along the bead from a place with something below it.
    loose: f64,
    /// The part of the highest beads of the supports that touches the part above.
    touching: f64,
}

/// The angle is that of the settings.
fn measure(preview: &Preview, gap: f64, reach: f64) -> Held {
    let slope = libm::tan(50.0_f64.to_radians());
    let bits = Bits::new(preview);
    let (mut over_air, mut held) = (0, 0);
    let mut stands: HashMap<usize, bool> = HashMap::new();
    let mut standing = vec![false; bits.all.len()];
    for (index, bit) in bits.all.iter().enumerate() {
        if bit.is_support {
            standing[index] = bit.bottom < 0.02 || bits.is_held(bit, 0.0, 0.0, |_| true);
            let stands = stands.entry(bit.bead).or_default();
            *stands |= standing[index];
        } else if bit.hangs
            && !bits.is_held(
                bit,
                0.0,
                slope * (bit.top - bit.bottom) - bit.width,
                |other| !other.is_support,
            )
        {
            // It is farther beyond the layer below than the largest angle allows.
            over_air += 1;
            let is_held = bits.is_held(bit, gap, reach, |other| other.is_support);
            held += usize::from(is_held);
        }
    }
    // Beads of the supports without others above them are there to hold up the part.
    let (mut tops, mut touching) = (0_u32, 0_u32);
    for bit in bits.all.iter().filter(|bit| bit.is_support) {
        let above = |is_support: bool, reach: f64| bits.air_above(bit, reach, is_support);
        if above(true, 0.0).is_some_and(|air| air < 0.5) {
            continue;
        }
        tops += 1;
        touching += u32::from(above(false, 0.0).is_some_and(|air| air < 0.02));
    }
    // How far each bit is from one that stands, counted in bits.
    let (mut loose, mut bits_of_supports) = (0_u32, 0_u32);
    let far = (2.0 / STEP) as usize;
    for (index, bit) in bits
        .all
        .iter()
        .enumerate()
        .filter(|(_, bit)| bit.is_support)
    {
        bits_of_supports += 1;
        let near = index.saturating_sub(far)..(index + far + 1).min(bits.all.len());
        let mut near = near.filter(|&near| bits.all[near].bead == bit.bead);
        if !near.any(|near| standing[near]) {
            loose += 1;
        }
    }
    Held {
        share: f64::from(held as u32) / f64::from(over_air.max(1) as u32),
        over_air,
        floating: stands.values().filter(|stands| !**stands).count(),
        supports: stands.len(),
        loose: f64::from(loose) / f64::from(bits_of_supports.max(1)),
        touching: f64::from(touching) / f64::from(tops.max(1)),
    }
}

fn preview(session: &mut Session, object: ObjectId) -> Preview {
    let objects = vec![object];
    let planned = session.run(&PlanObjects { objects }, &()).unwrap();
    session.preview(planned.plan).unwrap()
}

/// A leg with a top on one side and a slope of 63° from the vertical on the other one.
fn tree() -> CreateObject {
    let request = json!({ "name": "tree", "recipe": { "steps": [
        { "name": "leg", "do": { "add": { "shape": { "box": { "size_mm": [6.0, 20.0, 16.0] } } } } },
        { "name": "top", "do": { "add": {
            "shape": { "box": { "size_mm": [14.0, 20.0, 2.0] } }, "at_mm": [10.0, 0.0, 14.0],
        } } },
    ] } });
    serde_json::from_value(request).unwrap()
}

#[test]
fn supports_touch_what_they_hold_up_and_stand_on_something() {
    for layer in [0.2, 0.4] {
        for style in [SupportStyle::Lines, SupportStyle::Organic] {
            for shape in [LayerShape::Flat, LayerShape::Antialiased] {
                let mut settings = Settings::default();
                settings.process.supports = true;
                settings.process.support_style = style;
                settings.process.layer_height_mm = layer;
                settings.process.max_layer_height_mm = 0.42;
                settings.process.layer_shape = shape;
                let mut session = Session::default();
                session.run(&ChangeSettings { settings }, &()).unwrap();
                let object = session.run(&tree(), &()).unwrap().object;
                let preview = preview(&mut session, object);
                let reach = if style == SupportStyle::Lines {
                    0.3
                } else {
                    1.5
                };
                let held = measure(&preview, 0.0, reach);
                // Right above each other, and not only near.
                let tight = measure(&preview, 0.0, 0.0);
                let what = format!("{layer} {style:?} {shape:?}: {held:?}, {tight:?}");
                assert!(held.over_air > 100 && held.supports > 10, "{what}");
                assert!(held.share > 0.95, "{what}");
                assert!(tight.share > 0.95, "{what}");
                assert_eq!(held.floating, 0, "{what}");
                // The lines of a roof cross from branch to branch.
                assert!(held.loose < 0.02, "{what}");
            }
        }
    }
}

/// Below a slope, a tip is beside the wall of its layer. It must go on up to the next step, or there is a layer of air.
#[test]
fn branches_go_on_until_they_touch_a_slope() {
    let request = json!({ "name": "ball", "recipe": { "steps": [
        { "name": "leg", "do": { "add": { "shape": { "box": { "size_mm": [6.0, 6.0, 12.0] } } } } },
        { "name": "ball", "do": { "add": {
            "shape": { "sphere": { "radius_mm": 12.0 } }, "at_mm": [0.0, 0.0, 6.0],
        } } },
    ] } });
    let request: CreateObject = serde_json::from_value(request).unwrap();
    let mut settings = Settings::default();
    settings.process.supports = true;
    settings.process.support_style = SupportStyle::Organic;
    let mut session = Session::default();
    session.run(&ChangeSettings { settings }, &()).unwrap();
    let object = session.run(&request, &()).unwrap().object;
    let preview = preview(&mut session, object);
    let held = measure(&preview, 0.0, 0.0);
    assert!(held.over_air > 100 && held.share > 0.95, "{held:?}");
    assert!(held.touching > 0.8, "{held:?}");
    assert_eq!(held.floating, 0, "{held:?}");
}

#[test]
fn ties_join_the_supports_with_the_part_at_regular_heights() {
    let lines = |ties: bool, height: f64| {
        let mut settings = Settings::default();
        settings.process.supports = true;
        settings.process.support_style = SupportStyle::Organic;
        settings.process.support_ties = ties;
        settings.process.support_tie_height_mm = height;
        let mut session = Session::default();
        session.run(&ChangeSettings { settings }, &()).unwrap();
        let object = session.run(&tree(), &()).unwrap().object;
        let preview = preview(&mut session, object);
        // Those that end at the side of the leg, which is 6 mm wide, in the middle of the bed.
        let mut heights: Vec<i64> = preview
            .pieces
            .as_chunks::<{ Preview::STRIDE }>()
            .0
            .iter()
            .filter(|piece| Preview::ROLES.get(piece[9] as usize) == Some(&Role::Support))
            .filter(|piece| {
                let ends = [piece[0], piece[3]].map(|x| (f64::from(x) - 110.0).abs());
                ends.iter().any(|x| *x < 7.3) && (piece[0] - piece[3]).abs() > 0.3
            })
            .map(|piece| (f64::from(piece[2]) * 10.0).round() as i64)
            .collect();
        heights.dedup();
        heights
    };
    let (without, with) = (lines(false, 4.0), lines(true, 4.0));
    let new: Vec<_> = with.iter().filter(|z| !without.contains(z)).collect();
    assert_eq!(new, [&40, &80, &120], "{without:?} {with:?}");
}

/// Measures the supports of the model `MODEL`, with the settings `SETTINGS`.
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "needs a model"]
#[allow(clippy::print_stdout)]
fn measure_a_model() {
    let read = |name| std::fs::read(std::env::var(name).unwrap()).unwrap();
    let mut settings = Settings::default();
    if std::env::var_os("SETTINGS").is_some() {
        settings = serde_json::from_slice(&read("SETTINGS")).unwrap();
    }
    settings.process.supports = true;
    settings.process.support_skip_bridges = false;
    if std::env::var_os("ORGANIC").is_some() {
        settings.process.support_style = SupportStyle::Organic;
    }
    let mut session = Session::default();
    session.run(&ChangeSettings { settings }, &()).unwrap();
    let is_stl = std::env::var("MODEL").unwrap().ends_with("stl");
    let request = ImportModel {
        name: if is_stl { "model.stl" } else { "model.3mf" }.to_owned(),
        content: Bytes(read("MODEL")),
        ..ImportModel::default()
    };
    let object = session.run(&request, &()).unwrap().objects[0].object;
    let preview = preview(&mut session, object);
    println!("tight {:?}", measure(&preview, 0.0, 0.0));
    println!("{:?}", measure(&preview, 0.0, 1.5));
}
