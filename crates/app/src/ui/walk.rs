//! Following the path of the nozzle: where the user is, without any drawing.

use slicerin_engine::{Moment, Point3, Preview, Tools};

/// How the path advances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// In time, so a segment appears gradually.
    Time,
    /// Segment by segment. Each one appears complete.
    Segments,
}

/// A place in the path. It is in one layer, and can go on to the others.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Walk {
    /// The layer, counted from zero.
    pub layer: usize,
    /// How it advances.
    unit: Unit,
    /// The time since the start of the print, in seconds.
    time: f64,
    /// How many movements are complete.
    done: usize,
    /// Whether it advances by itself.
    pub is_playing: bool,
    /// Which of [`Unit::rates`] it uses.
    pub rate: usize,
    /// The part of the next segment that has already been waited for.
    rest: f64,
}

impl Unit {
    /// How fast it can play: the name, and the seconds or segments in each real second.
    pub fn rates(self) -> [(&'static str, f64); 4] {
        match self {
            Self::Time => [("×1", 1.0), ("×5", 5.0), ("×20", 20.0), ("×100", 100.0)],
            Self::Segments => [
                ("1 per s", 1.0),
                ("5 per s", 5.0),
                ("20 per s", 20.0),
                ("100 per s", 100.0),
            ],
        }
    }

    /// What one press of a key advances: a tenth of a second, or a segment.
    pub fn step(self) -> f64 {
        match self {
            Self::Time => 0.1,
            Self::Segments => 1.0,
        }
    }
}

impl Default for Walk {
    fn default() -> Self {
        Self {
            layer: 0,
            unit: Unit::Time,
            time: 0.0,
            done: 0,
            is_playing: false,
            rate: 1,
            rest: 0.0,
        }
    }
}

impl Walk {
    /// How it advances.
    pub fn unit(&self) -> Unit {
        self.unit
    }

    /// Advances in another way, from the same place.
    pub fn measure_in(&mut self, unit: Unit, preview: &Preview) {
        if self.unit == unit {
            return;
        }
        match unit {
            Unit::Time => {
                let last = self.done.checked_sub(1);
                let last = last.and_then(|index| preview.movements.get(index));
                self.time = last.map_or(0.0, |movement| movement.end);
            }
            // The segment that has started is complete.
            Unit::Segments => {
                let range = preview.movements_of(self.layer);
                let moment = preview.moment_at(self.time);
                self.done = (moment.movement + 1).clamp(range.start.min(range.end), range.end);
            }
        }
        self.unit = unit;
        self.rest = 0.0;
    }

    /// Goes to the start of a layer.
    pub fn go_to_layer(&mut self, layer: usize, preview: &Preview) {
        self.layer = layer.min(preview.layers.len().saturating_sub(1));
        self.time = times(preview, self.layer)[0];
        let range = preview.movements_of(self.layer);
        self.done = (range.start + 1).min(range.end);
        self.rest = 0.0;
    }

    /// Goes to where a movement of a layer is nearest to a point, or to its end if segments are
    /// complete.
    pub fn go_to_movement(
        &mut self,
        layer: usize,
        movement: usize,
        point: Point3,
        preview: &Preview,
    ) {
        /// How exactly the place in the movement is found: one part of so many.
        const PARTS: u32 = 100;
        self.go_to_layer(layer, preview);
        if let Some(found) = preview.movements.get(movement) {
            // Never the ends, because these belong to the neighbours too.
            let times = (1..PARTS).map(|part| {
                let share = f64::from(part) / f64::from(PARTS);
                let time = (1.0 - share) * found.start + share * found.end;
                let nozzle = preview.position(preview.moment_at(time));
                (nozzle.map_or(f64::INFINITY, |at| at.distance(point)), time)
            });
            let nearest = times.min_by(|a, b| a.0.total_cmp(&b.0));
            self.time = nearest.map_or(found.start, |(_, time)| time);
            self.done = movement + 1;
        }
    }

    /// Goes to where the print starts.
    pub fn go_to_start(&mut self, preview: &Preview) {
        self.go_to_layer(0, preview);
    }

    /// Goes to where the print ends.
    pub fn go_to_end(&mut self, preview: &Preview) {
        self.go_to_layer(usize::MAX, preview);
        self.time = times(preview, self.layer)[1];
        self.done = preview.movements.len();
    }

    /// The place in the layer, and the size of the layer: seconds or segments.
    pub fn place(&self, preview: &Preview) -> [f64; 2] {
        match self.unit {
            Unit::Time => {
                let [start, end] = times(preview, self.layer);
                [self.time - start, end - start]
            }
            Unit::Segments => {
                let range = preview.movements_of(self.layer);
                let done = self.done.saturating_sub(range.start);
                [done as f64, range.len() as f64]
            }
        }
    }

    /// Goes to a place in the layer, in seconds or segments.
    pub fn go_to(&mut self, place: f64, preview: &Preview) {
        let place = place.max(0.0);
        match self.unit {
            Unit::Time => {
                let [start, end] = times(preview, self.layer);
                self.time = (start + place).min(end);
            }
            Unit::Segments => {
                let range = preview.movements_of(self.layer);
                self.done = (range.start + place.round() as usize).min(range.end);
            }
        }
        self.rest = 0.0;
    }

    /// Goes forward or back by seconds or segments, also to other layers.
    pub fn advance(&mut self, by: f64, preview: &Preview) {
        let last = preview.layers.len().saturating_sub(1);
        match self.unit {
            Unit::Time => {
                self.time = (self.time + by).clamp(0.0, times(preview, last)[1]);
                while self.layer < last && self.time > times(preview, self.layer)[1] {
                    self.layer += 1;
                }
                while self.layer > 0 && self.time < times(preview, self.layer)[0] {
                    self.layer -= 1;
                }
            }
            Unit::Segments => {
                let total = self.rest + by;
                let whole = total.trunc();
                self.rest = total - whole;
                let end = preview.movements_of(last).end;
                self.done =
                    (self.done as f64 + whole).clamp(1.0_f64.min(end as f64), end as f64) as usize;
                while self.layer < last && self.done > preview.movements_of(self.layer).end {
                    self.layer += 1;
                }
                while self.layer > 0 && self.done <= preview.movements_of(self.layer).start {
                    self.layer -= 1;
                }
            }
        }
    }

    /// Goes to a time since the start of the print, in seconds. From now on it advances in time.
    pub fn go_to_time(&mut self, time: f64, preview: &Preview) {
        self.is_playing = false;
        self.measure_in(Unit::Time, preview);
        self.advance(time - self.time, preview);
    }

    /// Advances by itself for some real seconds, and stops at the end.
    pub fn play(&mut self, seconds: f64, preview: &Preview) {
        let (_, rate) = self.unit.rates()[self.rate];
        self.advance(seconds * rate, preview);
        self.is_playing &= !self.is_at_end(preview);
    }

    /// Whether there is nothing left.
    pub fn is_at_end(&self, preview: &Preview) -> bool {
        let last = preview.layers.len().saturating_sub(1);
        match self.unit {
            Unit::Time => self.time >= times(preview, last)[1],
            Unit::Segments => self.done >= preview.movements.len(),
        }
    }

    /// What is done.
    pub fn moment(&self, preview: &Preview) -> Moment {
        match self.unit {
            Unit::Time => preview.moment_at(self.time),
            Unit::Segments => preview.moment_after(self.done),
        }
    }

    /// Seconds since the start of the print.
    pub fn time(&self, preview: &Preview) -> f64 {
        match self.unit {
            Unit::Time => self.time,
            Unit::Segments => {
                let last = self.done.checked_sub(1);
                let last = last.and_then(|index| preview.movements.get(index));
                last.map_or(0.0, |movement| movement.end)
            }
        }
    }

    /// What the tools do now, and what they did during the movement before.
    pub fn tools(&self, preview: &Preview) -> [Tools; 2] {
        let moment = self.moment(preview);
        let now = match self.unit {
            Unit::Time => preview.tools_at(self.time),
            Unit::Segments => preview.tools_during(moment.movement),
        };
        // While it waits, the movement of the moment is the one before.
        let before = if moment.is_waiting {
            Some(moment.movement)
        } else {
            moment.movement.checked_sub(1)
        };
        let before = before.map_or_else(Tools::default, |index| preview.tools_during(index));
        [now, before]
    }
}

/// When a layer starts and ends, in seconds since the start of the print.
fn times(preview: &Preview, layer: usize) -> [f64; 2] {
    let end = |count: usize| {
        let last = count.checked_sub(1);
        let last = last.and_then(|index| preview.movements.get(index));
        last.map_or(0.0, |movement| movement.end)
    };
    let range = preview.movements_of(layer);
    [end(range.start), end(range.end)]
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use slicerin_engine::{Clock, Instant, Movement};

    use super::*;

    /// Two layers with two movements each, of 10 mm at 10 mm/s. The third one waits for 1 s.
    fn preview() -> Preview {
        let mut preview = Preview {
            layers: vec![2, 4],
            ..Preview::default()
        };
        let mut instants = Vec::new();
        for (index, start) in [0.0, 1.0, 3.0, 4.0].into_iter().enumerate() {
            let x = 10.0 * index as f32;
            preview
                .pieces
                .extend([x, 0.0, 0.0, x + 10.0, 0.0, 0.0, 0.4, 0.2, 10.0, 0.0]);
            preview.movements.push(Movement {
                pieces: index as u32 + 1,
                start,
                end: start + 1.0,
                distance: 10.0 * (index + 1) as f64,
                lines: [0, 0],
            });
            let distance = 10.0 * index as f64;
            if index == 2 {
                instants.push(Instant {
                    time: 2.0,
                    distance,
                    speed: 0.0,
                });
            }
            instants.push(Instant {
                time: start,
                distance,
                speed: 10.0,
            });
        }
        instants.push(Instant {
            time: 5.0,
            distance: 40.0,
            speed: 0.0,
        });
        preview.clock = Clock { instants };
        preview
    }

    #[test]
    fn it_goes_to_any_time() {
        let preview = preview();
        let mut walk = Walk::default();
        walk.measure_in(Unit::Segments, &preview);
        for (time, layer) in [(0.5, 0), (3.5, 1), (1.5, 0), (5.0, 1)] {
            walk.go_to_time(time, &preview);
            assert_eq!((walk.time(&preview), walk.layer), (time, layer));
        }
    }

    #[test]
    fn time_draws_a_segment_gradually() {
        let preview = preview();
        let mut walk = Walk::default();
        walk.go_to(0.25, &preview);
        let moment = walk.moment(&preview);
        assert_eq!((moment.movement, moment.piece, moment.share), (0, 0, 0.25));
        // The end of a layer still belongs to it.
        walk.go_to(9.0, &preview);
        assert_eq!((walk.layer, walk.place(&preview)), (0, [2.0, 2.0]));
        walk.advance(0.5, &preview);
        assert_eq!((walk.layer, walk.place(&preview)), (1, [0.5, 3.0]));
        let moment = walk.moment(&preview);
        assert!(moment.is_waiting && moment.movement == 1 && moment.share == 1.0);
        walk.advance(-1.0, &preview);
        assert_eq!((walk.layer, walk.place(&preview)), (0, [1.5, 2.0]));
        walk.advance(100.0, &preview);
        assert!(walk.is_at_end(&preview) && walk.layer == 1);
    }

    #[test]
    fn segments_appear_one_by_one() {
        let preview = preview();
        let mut walk = Walk::default();
        walk.go_to(0.5, &preview);
        walk.measure_in(Unit::Segments, &preview);
        assert_eq!(walk.place(&preview), [1.0, 2.0]);
        assert_eq!(walk.moment(&preview).share, 1.0);
        for expected in [(0, 2), (1, 3), (1, 4), (1, 4)] {
            walk.advance(1.0, &preview);
            assert_eq!((walk.layer, walk.done), expected);
        }
        for expected in [(1, 3), (0, 2), (0, 1), (0, 1)] {
            walk.advance(-1.0, &preview);
            assert_eq!((walk.layer, walk.done), expected);
        }
        walk.measure_in(Unit::Time, &preview);
        assert_eq!(walk.time, 1.0);
        walk.go_to_layer(1, &preview);
        assert_eq!((walk.time, walk.done), (2.0, 3));
    }

    #[test]
    fn it_goes_to_a_movement_and_to_both_ends() {
        let preview = preview();
        for unit in [Unit::Time, Unit::Segments] {
            let mut walk = Walk::default();
            walk.measure_in(unit, &preview);
            walk.go_to_movement(1, 2, Point3::new(25.0, 3.0, 0.0), &preview);
            let moment = walk.moment(&preview);
            let share = if unit == Unit::Time { 0.5 } else { 1.0 };
            assert_eq!((walk.layer, moment.movement), (1, 2));
            assert!((moment.share - share).abs() < 1e-6, "{}", moment.share);
            assert!(!moment.is_waiting);
            walk.go_to_end(&preview);
            assert!(walk.is_at_end(&preview) && walk.layer == 1);
            walk.go_to_start(&preview);
            assert_eq!((walk.layer, walk.moment(&preview).movement), (0, 0));
        }
    }

    #[test]
    fn it_plays_until_the_end() {
        let preview = preview();
        let mut walk = Walk {
            is_playing: true,
            ..Walk::default()
        };
        walk.measure_in(Unit::Segments, &preview);
        walk.go_to(1.0, &preview);
        // Five segments per second.
        for _ in 0..5 {
            walk.play(0.05, &preview);
        }
        assert_eq!(walk.done, 2);
        walk.play(9.0, &preview);
        assert!(!walk.is_playing && walk.is_at_end(&preview));
    }

    #[test]
    fn an_empty_plan_has_nothing_to_follow() {
        let preview = Preview::default();
        for unit in [Unit::Segments, Unit::Time] {
            let mut walk = Walk::default();
            walk.measure_in(unit, &preview);
            walk.go_to_layer(3, &preview);
            walk.advance(1.0, &preview);
            walk.advance(-1.0, &preview);
            assert_eq!(walk.moment(&preview), Moment::default());
            assert!(walk.is_at_end(&preview));
        }
    }
}
