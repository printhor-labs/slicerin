//! Speeds that change without jumps of the acceleration.

/// How often an interval is halved to find a speed or a time.
const HALVINGS: u32 = 40;

/// The smallest useful change of the speed on a ramp, compared with the speed.
const WORTH: f64 = 1e-3;

/// The largest error of a place, compared with the whole length.
const ROUNDING: f64 = 1e-12;

/// The shortest time in which the acceleration may appear, in seconds. It replaces a jerk without limit.
const SUDDEN: f64 = 1e-5;

/// A stretch of a plan that only respects the acceleration: the highest speed at each of its points. The square of the
/// speed goes evenly from one end to the other.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ceiling {
    pub length: f64,
    pub speeds: [f64; 2],
    /// The largest change of the speed. Where the speed rises or falls, it does so with this acceleration.
    pub acceleration: f64,
    /// The largest change of the acceleration. It may be infinite.
    pub jerk: f64,
}

/// A piece of the smooth motion, inside of one ceiling, with a constant jerk.
#[derive(Debug, Clone, Copy)]
pub(super) struct Piece {
    pub ceiling: usize,
    pub length: f64,
    pub speeds: [f64; 2],
    pub accelerations: [f64; 2],
    /// Its size.
    pub jerk: f64,
}

/// The time for a way with a constant jerk, from the speeds and accelerations at both ends.
///
/// The way is `T (v₀ + v₁) / 2 + T² (a₀ - a₁) / 12`, the integral of the parabola of the speed.
///
/// # References
///
/// - [Hermite interpolation](https://en.wikipedia.org/wiki/Hermite_interpolation)
pub(super) fn duration(length: f64, speeds: [f64; 2], accelerations: [f64; 2]) -> f64 {
    let mean = f64::midpoint(speeds[0], speeds[1]);
    let bend = (accelerations[0] - accelerations[1]) * length / 3.0;
    2.0 * length / (mean + (mean * mean + bend).max(0.0).sqrt())
}

/// A change of the speed that begins and ends without acceleration. It goes upwards; braking is the same in reverse.
#[derive(Debug, Clone, Copy)]
struct Ramp {
    /// Where it begins.
    at: f64,
    from: f64,
    to: f64,
    acceleration: f64,
    jerk: f64,
}

impl Ramp {
    /// The time in which the acceleration grows, which is also that in which it goes away, and the time between them.
    fn times(&self) -> [f64; 2] {
        let change = self.to - self.from;
        let growing = self.acceleration / self.jerk;
        if change >= self.acceleration * growing {
            [growing, change / self.acceleration - growing]
        } else {
            [(change / self.jerk).sqrt(), 0.0]
        }
    }

    fn length(&self) -> f64 {
        let [growing, even] = self.times();
        f64::midpoint(self.from, self.to) * (2.0 * growing + even)
    }

    fn end(&self) -> f64 {
        self.at + self.length()
    }

    /// Where it has reached a speed.
    fn reaches(&self, speed: f64) -> f64 {
        if speed <= self.from {
            return self.at;
        }
        if speed >= self.to {
            return self.end();
        }
        let [growing, even] = self.times();
        let bend = 0.5 * self.jerk * growing * growing;
        let gone = |time: f64, from: f64| from * time + self.jerk * time * time * time / 6.0;
        if speed - self.from <= bend {
            let time = (2.0 * (speed - self.from) / self.jerk).sqrt();
            self.at + gone(time, self.from)
        } else if self.to - speed >= bend && even > 0.0 {
            let peak = self.jerk * growing;
            let time = (speed - self.from - bend) / peak;
            self.at + gone(growing, self.from) + f64::midpoint(self.from + bend, speed) * time
        } else {
            let left = (2.0 * (self.to - speed) / self.jerk).sqrt();
            self.end() - (self.to * left - self.jerk * left * left * left / 6.0)
        }
    }
}

/// The ceilings, seen from one of both ends.
#[derive(Clone, Copy)]
struct Road<'a> {
    ceilings: &'a [Ceiling],
    /// Where each one begins, and the end of the last one.
    nodes: &'a [f64],
    is_backwards: bool,
}

impl Road<'_> {
    fn total(&self) -> f64 {
        self.nodes[self.ceilings.len()]
    }

    /// A ceiling and its two ends.
    fn get(&self, index: usize) -> (Ceiling, [f64; 2]) {
        if !self.is_backwards {
            return (
                self.ceilings[index],
                [self.nodes[index], self.nodes[index + 1]],
            );
        }
        let index = self.ceilings.len() - 1 - index;
        let mut ceiling = self.ceilings[index];
        ceiling.speeds.reverse();
        let total = self.total();
        (
            ceiling,
            [total - self.nodes[index + 1], total - self.nodes[index]],
        )
    }
}

impl Ceiling {
    /// The highest speed at a share of its length.
    fn at(&self, share: f64) -> f64 {
        let [a, b] = self.speeds;
        if a == b {
            return a;
        }
        let share = share.clamp(0.0, 1.0);
        (a * a + (b * b - a * a) * share).max(0.0).sqrt()
    }

    fn limited_jerk(&self) -> f64 {
        self.jerk.min(self.acceleration / SUDDEN)
    }
}

/// Ramps one after another, each as high as the ceilings allow, with even speeds between them.
struct Chain<'a> {
    road: Road<'a>,
    /// The ceiling where it goes on.
    index: usize,
    at: f64,
    first: f64,
    speed: f64,
    start: f64,
    fastest: f64,
    is_blocked: bool,
    ramps: Vec<Ramp>,
}

impl<'a> Chain<'a> {
    fn new(road: Road<'a>, index: usize, speed: f64, fastest: f64) -> Self {
        let at = if index < road.ceilings.len() {
            road.get(index).1[0]
        } else {
            road.total()
        };
        Self {
            road,
            index,
            at,
            first: speed,
            speed,
            start: at,
            fastest,
            is_blocked: false,
            ramps: Vec::new(),
        }
    }

    /// The ramp to a speed, if it stays below all ceilings.
    ///
    /// On a ceiling that rises, it does so with the largest acceleration, so a ramp that is below it at its start stays
    /// below it. Under one that is level or falls, only the end matters.
    fn ramp_to(&self, to: f64) -> Option<Ramp> {
        let first = self.road.get(self.index).0;
        let mut ramp = Ramp {
            at: self.at,
            from: self.speed,
            to,
            acceleration: first.acceleration,
            jerk: first.limited_jerk(),
        };
        'again: loop {
            let end = ramp.end();
            for index in self.index.. {
                if index == self.road.ceilings.len() {
                    return None;
                }
                let (ceiling, [low, high]) = self.road.get(index);
                if index > self.index && low >= end {
                    return Some(ramp);
                }
                let jerk = ceiling.limited_jerk();
                if ceiling.acceleration < ramp.acceleration || jerk < ramp.jerk {
                    ramp.acceleration = ramp.acceleration.min(ceiling.acceleration);
                    ramp.jerk = ramp.jerk.min(jerk);
                    continue 'again;
                }
                let [before, after] = ceiling.speeds;
                let is_below = if after > before {
                    index == self.index || before >= to || low <= ramp.reaches(before)
                } else if end <= high {
                    ceiling.at((end - low) / (high - low)) >= to
                } else {
                    after >= to || high <= ramp.reaches(after)
                };
                if !is_below {
                    return None;
                }
                if end <= high {
                    return Some(ramp);
                }
            }
        }
    }

    /// Adds the next ramp. False if there is no more.
    fn advance(&mut self) -> bool {
        while !self.is_blocked && self.index < self.road.ceilings.len() {
            let least = self.speed + WORTH * self.fastest.min(self.speed + 1.0);
            if least < self.fastest
                && let Some(ramp) = self.ramp_to(least)
            {
                let ramp = self.highest(ramp);
                (self.at, self.speed) = (ramp.end(), ramp.to);
                self.ramps.push(ramp);
                while self.index < self.road.ceilings.len()
                    && self.road.get(self.index).1[1] <= self.at
                {
                    self.index += 1;
                }
                return true;
            }
            // On at the same speed, up to the next ceiling.
            let (ceiling, [_, end]) = self.road.get(self.index);
            self.is_blocked = ceiling.speeds[1] < self.speed;
            self.at = end;
            self.index += 1;
        }
        false
    }

    /// The highest ramp from here, given one that is possible.
    fn highest(&self, mut found: Ramp) -> Ramp {
        let (mut step, mut limit) = (found.to - found.from, self.fastest);
        // First larger and larger steps, so that a short ramp does not look far ahead.
        loop {
            let to = found.from + 2.0 * step;
            if to >= limit {
                break;
            }
            if let Some(ramp) = self.ramp_to(to) {
                (found, step) = (ramp, 2.0 * step);
            } else {
                limit = to;
                break;
            }
        }
        if let Some(ramp) = self.ramp_to(limit) {
            return ramp;
        }
        while limit - found.to > 0.1 * WORTH * found.to {
            let middle = f64::midpoint(found.to, limit);
            match self.ramp_to(middle) {
                Some(ramp) => found = ramp,
                None => limit = middle,
            }
        }
        found
    }

    /// Where it has a speed for the first time and no acceleration, if not after a place.
    fn reach(&mut self, speed: f64, before: f64) -> Option<f64> {
        if speed <= self.first {
            return Some(self.start);
        }
        while self.speed < speed {
            if self.at >= before || !self.advance() {
                return None;
            }
        }
        let index = self.ramps.partition_point(|ramp| ramp.to < speed);
        let end = Ramp {
            to: speed,
            ..self.ramps[index]
        }
        .end();
        (end <= before).then_some(end)
    }

    /// The ramps up to a speed that it reaches.
    fn up_to(&self, speed: f64) -> impl DoubleEndedIterator<Item = Ramp> {
        let ramps = self.ramps.iter().filter(move |ramp| ramp.from < speed);
        ramps.map(move |ramp| Ramp {
            to: ramp.to.min(speed),
            ..*ramp
        })
    }
}

/// A place where the speed is lowest, so that it has no acceleration there.
struct Valley<'a> {
    node: usize,
    speed: f64,
    /// The speeds after it, and those before it in reverse.
    after: Chain<'a>,
    before: Chain<'a>,
}

/// The same motion, but the acceleration changes gradually. The ceilings begin and end at rest, and go on where the one
/// before ends.
///
/// The result is never above a ceiling. Where the speed is lowest it has no acceleration, and this is no loss. Between
/// two such places it rises with ramps in the shape of an S, each one over as many ceilings as possible, and falls in
/// the same way. So a line of many short curves does not stop the acceleration at each of them. A place that cannot be
/// reached with its speed is not one of the lowest, and the speed goes on below it.
///
/// # References
///
/// - L. Biagiotti and C. Melchiorri (2008), *Trajectory Planning for Automatic Machines and Robots*, section 3.4,
///   [doi:10.1007/978-3-540-85629-0](https://doi.org/10.1007/978-3-540-85629-0)
pub(super) fn smoothed(ceilings: &[Ceiling]) -> Vec<Piece> {
    let mut nodes = Vec::with_capacity(ceilings.len() + 1);
    let mut total = 0.0;
    nodes.push(total);
    for ceiling in ceilings {
        total += ceiling.length;
        nodes.push(total);
    }
    let [ahead, back] = [false, true].map(|is_backwards| Road {
        ceilings,
        nodes: &nodes,
        is_backwards,
    });
    let speeds = ceilings.iter().map(|ceiling| ceiling.speeds[1]);
    let fastest = speeds.fold(0.0, f64::max);
    let mut valleys: Vec<Valley> = Vec::new();
    for node in lowest(ceilings) {
        let speed = ceilings.get(node).map_or(0.0, |ceiling| ceiling.speeds[0]);
        let mut before = Chain::new(back, ceilings.len() - node, speed, fastest);
        let mut is_reached = true;
        while let Some(last) = valleys.last_mut() {
            if last.speed < speed {
                is_reached = last.after.reach(speed, nodes[node]).is_some();
                break;
            }
            if before.reach(last.speed, total - nodes[last.node]).is_some() {
                break;
            }
            valleys.pop();
        }
        if is_reached {
            let after = Chain::new(ahead, node, speed, fastest);
            valleys.push(Valley {
                node,
                speed,
                after,
                before,
            });
        }
    }
    let mut writer = Writer {
        ceilings,
        rounding: ROUNDING * total,
        index: 0,
        left: 0.0,
        pieces: Vec::with_capacity(2 * ceilings.len()),
    };
    for index in 1..valleys.len() {
        let [from, to] = &mut valleys[index - 1..=index] else {
            continue;
        };
        let top = highest(from, to, ceilings, &nodes);
        writer.index = from.node;
        writer.left = ceilings[from.node].length;
        let mut at = nodes[from.node];
        let mut speed = from.speed;
        for ramp in from.after.up_to(top) {
            writer.even(ramp.at - at, speed);
            writer.ramp(&ramp, false);
            (at, speed) = (ramp.end(), ramp.to);
        }
        for ramp in to.before.up_to(top).rev() {
            writer.even(total - ramp.end() - at, ramp.to);
            writer.ramp(&ramp, true);
            (at, speed) = (total - ramp.at, ramp.from);
        }
        writer.even(nodes[to.node] - at, speed);
        writer.finish(to.node);
    }
    writer.pieces
}

/// The nodes where the ceilings are lowest, and both ends. A level place has two.
fn lowest(ceilings: &[Ceiling]) -> Vec<usize> {
    let mut nodes = Vec::new();
    if ceilings.is_empty() {
        return nodes;
    }
    nodes.push(0);
    // Where the ceilings fell last, if they have not risen since then.
    let mut fell = None;
    for (index, ceiling) in ceilings.iter().enumerate() {
        let [before, after] = ceiling.speeds;
        if after < before {
            fell = Some(index + 1);
        } else if after > before
            && let Some(start) = fell.take()
        {
            nodes.push(start);
            if index > start {
                nodes.push(index);
            }
        }
    }
    nodes.push(ceilings.len());
    nodes
}

/// The highest speed between two valleys.
fn highest(from: &mut Valley, to: &mut Valley, ceilings: &[Ceiling], nodes: &[f64]) -> f64 {
    let total = nodes[ceilings.len()];
    let (start, end) = (nodes[from.node], nodes[to.node]);
    let own = from.node..to.node;
    let mut is_possible = |speed: f64| {
        let up = from.after.reach(speed, end)?;
        let down = total - to.before.reach(speed, total - start)?;
        let is_free = own.clone().all(|index| {
            let (low, high) = (nodes[index].max(up), nodes[index + 1].min(down));
            let share = |at: f64| (at - nodes[index]) / ceilings[index].length;
            let free = |at: f64| ceilings[index].at(share(at)) * (1.0 + 1e-9) >= speed;
            low >= high || free(low) && free(high)
        });
        (up <= down && is_free).then_some(())
    };
    let mut low = from.speed.max(to.speed);
    let tops = ceilings[own.clone()].iter().map(|own| own.speeds[1]);
    let mut high = tops.fold(low, f64::max);
    if is_possible(high).is_some() {
        return high;
    }
    for _ in 0..HALVINGS {
        let middle = f64::midpoint(low, high);
        if is_possible(middle).is_some() {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

/// Divides the motion at the ends of the ceilings.
struct Writer<'a> {
    ceilings: &'a [Ceiling],
    /// Lengths up to this only come from rounding.
    rounding: f64,
    index: usize,
    /// What is left of the current ceiling.
    left: f64,
    pieces: Vec<Piece>,
}

impl Writer<'_> {
    fn even(&mut self, length: f64, speed: f64) {
        if speed > 0.0 && length > 0.0 {
            self.run(speed, 0.0, 0.0, length / speed);
        }
    }

    fn ramp(&mut self, ramp: &Ramp, is_braking: bool) {
        let [growing, even] = ramp.times();
        let jerk = if is_braking { -ramp.jerk } else { ramp.jerk };
        let peak = jerk * growing;
        let bend = 0.5 * peak * growing;
        let [from, to] = if is_braking {
            [ramp.to, ramp.from]
        } else {
            [ramp.from, ramp.to]
        };
        self.run(from, 0.0, jerk, growing);
        self.run(from + bend, peak, 0.0, even);
        self.run(to - bend, peak, -jerk, growing);
    }

    /// A motion with a constant jerk.
    fn run(&mut self, mut speed: f64, mut acceleration: f64, jerk: f64, mut time: f64) {
        while time > 0.0 {
            while self.left <= self.rounding && self.index + 1 < self.ceilings.len() {
                self.pass();
            }
            let gone = |t: f64| t * (speed + t * (0.5 * acceleration + t * jerk / 6.0));
            let length = gone(time);
            let is_last =
                length <= self.left + self.rounding || self.index + 1 >= self.ceilings.len();
            let mut passed = time;
            if !is_last {
                let (mut low, mut high) = (0.0, time);
                while high - low > 1e-14 * time {
                    let middle = f64::midpoint(low, high);
                    if middle <= low || middle >= high {
                        break;
                    }
                    if gone(middle) < self.left {
                        low = middle;
                    } else {
                        high = middle;
                    }
                }
                passed = high;
            }
            let length = if is_last { length } else { self.left };
            let after = [
                (speed + passed * (acceleration + 0.5 * passed * jerk)).max(0.0),
                acceleration + passed * jerk,
            ];
            if length > 0.0 {
                self.pieces.push(Piece {
                    ceiling: self.index,
                    length,
                    speeds: [speed, after[0]],
                    accelerations: [acceleration, after[1]],
                    jerk: jerk.abs(),
                });
            }
            [speed, acceleration] = after;
            if is_last {
                self.left -= length;
                return;
            }
            self.index += 1;
            self.left = self.ceilings[self.index].length;
            time -= passed;
        }
    }

    /// Up to a node, where only what rounding left is missing.
    fn finish(&mut self, node: usize) {
        while self.index < node {
            self.pass();
        }
    }

    /// Goes on to the next ceiling. What was left of this one is added to the last piece.
    fn pass(&mut self) {
        if let Some(last) = self.pieces.last_mut() {
            last.length = (last.length + self.left).max(0.5 * last.length);
        }
        self.index += 1;
        self.left = self.ceilings.get(self.index).map_or(0.0, |own| own.length);
    }
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    /// The fastest plan within an acceleration, for stretches with a length, a highest speed and an acceleration.
    fn ceilings(stretches: &[(f64, f64, f64)], jerk: f64) -> Vec<Ceiling> {
        let count = stretches.len();
        let mut squares = vec![0.0; count + 1];
        for index in 1..count {
            let limit = stretches[index - 1].1.min(stretches[index].1);
            squares[index] = limit * limit;
        }
        let gain = |index: usize| 2.0 * stretches[index].0 * stretches[index].2;
        for index in (0..count).rev() {
            squares[index] = f64::min(squares[index], squares[index + 1] + gain(index));
        }
        for index in 0..count {
            squares[index + 1] = f64::min(squares[index + 1], squares[index] + gain(index));
        }
        let mut ceilings = Vec::new();
        for (index, (length, speed, acceleration)) in stretches.iter().copied().enumerate() {
            let [a, b] = [squares[index], squares[index + 1]];
            let top = (0.5 * (a + b + gain(index)))
                .min(speed * speed)
                .max(a)
                .max(b);
            let (up, down) = (
                0.5 * (top - a) / acceleration,
                0.5 * (top - b) / acceleration,
            );
            for (length, from, to) in [(up, a, top), (length - up - down, top, top), (down, top, b)]
            {
                if length > 0.0 {
                    ceilings.push(Ceiling {
                        length,
                        speeds: [from.sqrt(), to.sqrt()],
                        acceleration,
                        jerk,
                    });
                }
            }
        }
        ceilings
    }

    fn time(pieces: &[Piece]) -> f64 {
        let times = pieces
            .iter()
            .map(|piece| duration(piece.length, piece.speeds, piece.accelerations));
        times.sum()
    }

    fn plan(stretches: &[(f64, f64, f64)], jerk: f64) -> f64 {
        time(&smoothed(&ceilings(stretches, jerk)))
    }

    #[test]
    fn a_long_way_has_the_time_of_the_textbook() {
        // Up to 100 mm/s with 1000 mm/s² and 20000 mm/s³: 0.1 s and 0.05 s more, at both ends.
        let expected = 200.0 / 100.0 + 0.1 + 0.05;
        assert!((plan(&[(200.0, 100.0, 1000.0)], 20_000.0) - expected).abs() < 1e-6);
        // Too short for the acceleration: four times ∛(length / 2 jerk).
        let expected = 4.0 * libm::cbrt(1.0 / 40_000.0);
        assert!((plan(&[(1.0, 100.0, 1000.0)], 20_000.0) - expected).abs() < 1e-6);
    }

    #[test]
    fn many_short_pieces_are_like_a_long_one() {
        let whole = plan(&[(60.0, 100.0, 1000.0)], 20_000.0);
        let pieces = vec![(0.1, 100.0, 1000.0); 600];
        assert!((plan(&pieces, 20_000.0) / whole - 1.0).abs() < 1e-3);
        // Also if the limits change a little all the time.
        let uneven = (0..600).map(|index| (0.1, 100.0 - f64::from(index % 3), 1000.0));
        let uneven = plan(&uneven.collect::<Vec<_>>(), 20_000.0);
        assert!(uneven < 1.05 * whole, "{uneven} {whole}");
    }

    #[test]
    fn a_very_large_jerk_changes_nothing() {
        let stretches = [(5.0, 80.0, 1000.0), (3.0, 20.0, 500.0), (9.0, 60.0, 1000.0)];
        let ceilings = ceilings(&stretches, f64::INFINITY);
        let before = ceilings
            .iter()
            .map(|own| 2.0 * own.length / (own.speeds[0] + own.speeds[1]));
        let before: f64 = before.sum();
        let after = time(&smoothed(&ceilings));
        assert!(after >= before && after < 1.01 * before, "{after} {before}");
    }

    proptest! {
        /// Follows the motion step by step, and compares it with all limits.
        #[test]
        fn the_motion_is_smooth_and_below_the_ceilings(
            stretches in vec((0.01..20.0_f64, 2.0..200.0_f64, 100.0..3000.0_f64), 1..30),
            scale in prop_oneof![Just(1.0), Just(0.02)],
            jerk in 500.0..200_000.0_f64,
            others in vec(0.1..1.0_f64, 5),
        ) {
            let stretches: Vec<_> = stretches.into_iter().map(|(l, v, a)| (scale * l, v, a)).collect();
            let mut ceilings = ceilings(&stretches, jerk);
            for (ceiling, other) in ceilings.iter_mut().zip(others.iter().cycle()) {
                ceiling.jerk *= other;
            }
            let pieces = smoothed(&ceilings);
            let mut gone = vec![0.0; ceilings.len()];
            let (mut speed, mut acceleration) = (0.0, 0.0);
            for piece in &pieces {
                let ceiling = &ceilings[piece.ceiling];
                prop_assert!((piece.speeds[0] - speed).abs() < 1e-6 && (piece.accelerations[0] - acceleration).abs() < 1e-3,
                    "{piece:?} {speed} {acceleration}");
                let seconds = duration(piece.length, piece.speeds, piece.accelerations);
                prop_assert!(seconds.is_finite() && seconds > 0.0);
                let jerk = if piece.accelerations[1] < piece.accelerations[0] { -piece.jerk } else { piece.jerk };
                for step in 0..=10 {
                    let t = seconds * f64::from(step) / 10.0;
                    let own = piece.speeds[0] + t * (piece.accelerations[0] + 0.5 * t * jerk);
                    let way = t * (piece.speeds[0] + t * (0.5 * piece.accelerations[0] + t * jerk / 6.0));
                    let most = ceiling.at((gone[piece.ceiling] + way) / ceiling.length);
                    prop_assert!(own <= most + 1e-4 * most.max(1.0), "{own} {most} {piece:?} {ceiling:?}");
                    prop_assert!((piece.accelerations[0] + t * jerk).abs() <= ceiling.acceleration * (1.0 + 1e-6));
                }
                prop_assert!(piece.jerk <= ceiling.jerk, "{piece:?} {ceiling:?}");
                gone[piece.ceiling] += piece.length;
                [speed, acceleration] = [piece.speeds[1], piece.accelerations[1]];
            }
            prop_assert!(speed < 1e-3 && acceleration.abs() < 1e-1, "{speed} {acceleration}");
            let whole: f64 = ceilings.iter().map(|own| own.length).sum();
            prop_assert!((gone.iter().sum::<f64>() - whole).abs() < 1e-9 * whole.max(1.0));
        }
    }
}
