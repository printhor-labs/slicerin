//! What is left of the material while a cutter works on it from one side after another.

use slicerin_kernel::{Affine3, Bite, Ceiling, Cutter, HeightField, Point3, SeenFrom};

use crate::verify::CONTACT;
use crate::{Blank, Turn};

/// Where the part has nothing, far below everything.
const NOTHING: f64 = -1e4;

/// The material of a program, with one surface for each side from which it was cut.
///
/// What lies below all of these surfaces is still there; see [`HeightField::lower_to`].
#[derive(Debug, Clone)]
pub struct Material<'a> {
    blanks: &'a [Blank],
    /// The surface of each side that was in use.
    left: Vec<Option<HeightField>>,
    side: usize,
    /// Above the surface and above the part of the side that is up.
    ceilings: [Ceiling; 2],
}

impl<'a> Material<'a> {
    /// The material before the first cut, with the first side up. `None` without any.
    pub fn new(blanks: &'a [Blank]) -> Option<Self> {
        let mut left = vec![None; blanks.len()];
        *left.first_mut()? = Some(blanks[0].stock.clone());
        let ceilings = [
            Ceiling::new(&blanks[0].stock),
            Ceiling::new(&blanks[0].part),
        ];
        Some(Self {
            ceilings,
            blanks,
            left,
            side: 0,
        })
    }

    /// The sides, in the order of their numbers.
    pub fn blanks(&self) -> &'a [Blank] {
        self.blanks
    }

    /// The side that is up, counted from zero.
    pub fn side(&self) -> usize {
        self.side
    }

    /// The side with a position of the rotary axes.
    pub fn side_of(&self, turn: &Turn) -> Option<usize> {
        self.blanks.iter().position(|blank| blank.turn == *turn)
    }

    /// What must not be cut, seen from the side that is up.
    pub fn blank(&self) -> &'a Blank {
        &self.blanks[self.side]
    }

    /// The surface of the material, seen from the side that is up.
    pub fn surface(&self) -> &HeightField {
        self.left[self.side]
            .as_ref()
            .unwrap_or(&self.blanks[self.side].stock)
    }

    /// Turns another side up.
    ///
    /// # Panics
    ///
    /// If there is no such side.
    pub fn turn(&mut self, side: usize) {
        let surface = self.seen_from(side);
        self.ceilings = [
            Ceiling::new(&surface),
            Ceiling::new(&self.blanks[side].part),
        ];
        self.left[side] = Some(surface);
        self.side = side;
    }

    /// The material, seen from one of the sides.
    fn seen_from(&self, side: usize) -> HeightField {
        let blank = &self.blanks[side];
        let own = self.left[side].as_ref().unwrap_or(&blank.stock);
        // From this side to the position before any turn, and on to the others.
        let back = blank.turn.place().inverse().unwrap_or(Affine3::IDENTITY);
        let others = self.left.iter().zip(self.blanks).enumerate();
        let others = others.filter(|(other, _)| *other != side);
        let others: Vec<SeenFrom> = others
            .filter_map(|(_, (field, blank))| {
                Some(SeenFrom {
                    field: field.as_ref()?,
                    place: blank.turn.place() * back,
                })
            })
            .collect();
        if others.is_empty() {
            return own.clone();
        }
        let part = blank.part.heights();
        let lowest = part.iter().copied().filter(|z| f64::from(*z) > NOTHING);
        let lowest = lowest.fold(f32::INFINITY, f32::min);
        let bottom = own.heights().iter().copied().fold(lowest, f32::min);
        let mut seen = own.clone();
        seen.lower_to(&others, blank.lowest.min(f64::from(bottom)));
        // No cut has touched the part, and a wall that another side made is only known up to the
        // distance between two lines. What is nearer to the part than that is taken for the part.
        let unsure = (1.5 * own.step() + CONTACT) as f32;
        let heights = seen.heights().iter().zip(part);
        let heights =
            heights.map(|(seen, part)| if *seen <= part + unsure { *part } else { *seen });
        let heights: Vec<f32> = heights.collect();
        let [columns, _] = own.size();
        HeightField::from_heights(own.place(0, 0), own.step(), columns, heights).unwrap_or(seen)
    }

    /// Where a cutter goes deepest into the material on a straight way, if by more than `allowed` mm.
    pub fn deepest(&self, cutter: Cutter, from: Point3, to: Point3, allowed: f64) -> Option<Bite> {
        if self.ceilings[0].is_clear(cutter, from, to, allowed) {
            return None;
        }
        self.surface().deepest(cutter, from, to, allowed)
    }

    /// Where a cutter goes deepest into the part on a straight way, if by more than `allowed` mm.
    pub fn deepest_in_part(
        &self,
        cutter: Cutter,
        from: Point3,
        to: Point3,
        allowed: f64,
    ) -> Option<Bite> {
        if self.ceilings[1].is_clear(cutter, from, to, allowed) {
            return None;
        }
        self.blank().part.deepest(cutter, from, to, allowed)
    }

    /// Removes what a cutter meets on a straight way, and returns its volume, in mm³.
    pub fn cut(&mut self, cutter: Cutter, from: Point3, to: Point3) -> f64 {
        let field = &mut self.left[self.side];
        field
            .as_mut()
            .map_or(0.0, |field| field.remove(cutter, from, to))
    }

    /// The surface of what is left, seen from each side.
    pub fn finish(self) -> Vec<HeightField> {
        (0..self.blanks.len())
            .map(|side| self.seen_from(side))
            .collect()
    }
}
