//! When the tool is where.

use serde::{Deserialize, Serialize};

/// The tool at one time.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Instant {
    /// Time since the start, in seconds.
    pub time: f64,
    /// Length of the path up to here, in mm.
    pub distance: f64,
    /// Speed along the path, in mm/s.
    pub speed: f64,
}

/// The motion of a whole program: the instants at which the acceleration changes its course, in order. Between two of
/// them it is constant or changes evenly, and while the tool waits it is zero. Where the speed jumps, there are two at
/// the same time: the first one has the speed before, and the second one that after it.
///
/// As in [`Statistics::duration`](crate::Statistics::duration), heating and finding the origin
/// take no time, because it is not known.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Clock {
    /// The instants. The last one is the end.
    pub instants: Vec<Instant>,
}

/// The motion of a program, and when each of its steps ends.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Timeline {
    /// The motion.
    pub clock: Clock,
    /// The end of each step. Each one starts where the previous one ends.
    pub ends: Vec<Instant>,
    /// How the rotary axes turn while nothing else happens, in order.
    pub slews: Vec<Slew>,
}

/// How the rotary axes go to another position.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Slew {
    /// The number of the step.
    pub step: usize,
    /// The motion since the start of the step. Its distance is not a length but the share of the way that is done,
    /// from 0 to 1.
    pub clock: Clock,
}

impl Clock {
    /// The time at which everything ends, in seconds.
    pub fn duration(&self) -> f64 {
        self.instants.last().map_or(0.0, |end| end.time)
    }

    /// The length of the path at a time, in mm. Before the start and after the end, the tool
    /// is at the ends of the path.
    ///
    /// Between two instants it is the cubic polynomial with their distances and speeds.
    ///
    /// # References
    ///
    /// - [Cubic Hermite spline](https://en.wikipedia.org/wiki/Cubic_Hermite_spline)
    pub fn distance_at(&self, time: f64) -> f64 {
        let after = self.instants.partition_point(|at| at.time <= time);
        let end = self.instants.get(after);
        let start = after.checked_sub(1).and_then(|i| self.instants.get(i));
        match (start, end) {
            (Some(start), Some(end)) => {
                let (length, total) = (end.distance - start.distance, end.time - start.time);
                let share = (time - start.time) / total;
                let (from, to) = (start.speed * total, end.speed * total);
                let square = 3.0 * length - 2.0 * from - to;
                let cube = from + to - 2.0 * length;
                let gone = share * (from + share * (square + share * cube));
                start.distance + gone.clamp(0.0, length)
            }
            (Some(only), None) | (None, Some(only)) => only.distance,
            (None, None) => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn it_accelerates_waits_and_brakes() {
        let at = |time, distance, speed| Instant {
            time,
            distance,
            speed,
        };
        // 2 s from 0 to 10 mm/s, a wait of 1 s after stopping at once, and 1 s of braking.
        let clock = Clock {
            instants: vec![
                at(0.0, 0.0, 0.0),
                at(2.0, 10.0, 10.0),
                at(2.0, 10.0, 0.0),
                at(3.0, 10.0, 0.0),
                at(3.0, 10.0, 8.0),
                at(4.0, 14.0, 0.0),
            ],
        };
        let expected = [
            (-1.0, 0.0),
            (0.0, 0.0),
            (1.0, 2.5),
            (2.0, 10.0),
            (2.5, 10.0),
            (3.5, 13.0),
            (4.0, 14.0),
            (9.0, 14.0),
        ];
        for (time, distance) in expected {
            assert_eq!(clock.distance_at(time), distance, "{time}");
        }
        // The acceleration grows evenly up to 6 mm/s²: t³ in one second.
        let clock_of_a_ramp = Clock {
            instants: vec![at(0.0, 0.0, 0.0), at(1.0, 1.0, 3.0)],
        };
        assert_eq!(clock_of_a_ramp.distance_at(0.5), 0.125);
        assert_eq!(clock.duration(), 4.0);
        assert_eq!(Clock::default().distance_at(1.0), 0.0);
    }
}
