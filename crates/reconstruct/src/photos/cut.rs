//! The cheapest way to divide a picture into two parts.

use std::collections::VecDeque;

/// The steps to the eight neighbours of a pixel. The opposite of number `i` is number `7 - i`.
pub const STEPS: [[isize; 2]; 8] = [
    [-1, -1],
    [0, -1],
    [1, -1],
    [-1, 0],
    [1, 0],
    [-1, 1],
    [0, 1],
    [1, 1],
];

/// Which tree a pixel belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tree {
    None,
    Inside,
    Outside,
}

/// How a pixel is connected to the root of its tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Parent {
    None,
    Root,
    /// The neighbour with this number.
    Step(u8),
}

/// A picture whose pixels are to be divided into an inside and an outside.
///
/// Numbers are whole, so that the result is the same on every machine.
#[derive(Debug, Clone)]
pub struct Cut {
    width: usize,
    /// How much more it costs to put a pixel outside than inside, as far as it is not used up.
    wish: Vec<i32>,
    /// What it still costs to separate a pixel from each neighbour.
    links: Vec<[i32; 8]>,
    tree: Vec<Tree>,
    parent: Vec<Parent>,
}

impl Cut {
    /// `wish` is positive for pixels that should be inside, and `link` tells what it costs to
    /// separate a pixel from its neighbour with this number. It must be the same from both sides.
    pub fn new(width: usize, wish: Vec<i32>, link: impl Fn(usize, usize, usize) -> i32) -> Self {
        let height = wish.len() / width.max(1);
        let mut links = vec![[0; 8]; wish.len()];
        for (index, links) in links.iter_mut().enumerate() {
            let (x, y) = (index % width, index / width);
            for (number, [dx, dy]) in STEPS.iter().enumerate() {
                let (nx, ny) = (x.wrapping_add_signed(*dx), y.wrapping_add_signed(*dy));
                if nx < width && ny < height {
                    links[number] = link(index, ny * width + nx, number);
                }
            }
        }
        Self {
            width,
            tree: vec![Tree::None; wish.len()],
            parent: vec![Parent::None; wish.len()],
            wish,
            links,
        }
    }

    fn neighbour(&self, index: usize, step: usize) -> usize {
        let [dx, dy] = STEPS[step];
        index.wrapping_add_signed(dy * self.width as isize + dx)
    }

    /// What can still flow from the inside to the outside between a pixel of a tree and its
    /// neighbour, in the direction of that tree. The neighbour must exist.
    fn room(&self, index: usize, step: usize, tree: Tree) -> i32 {
        if tree == Tree::Inside {
            self.links[index][step]
        } else {
            self.links[self.neighbour(index, step)][7 - step]
        }
    }

    fn is_edge(&self, index: usize, step: usize) -> bool {
        let [dx, dy] = STEPS[step];
        let (x, y) = (index % self.width, index / self.width);
        x.wrapping_add_signed(dx) >= self.width
            || y.wrapping_add_signed(dy) >= self.wish.len() / self.width
    }

    /// Divides the picture: the sum of the wishes that are not granted and of the links that are cut
    /// is as small as possible. Returns which pixels are inside.
    ///
    /// By the theorem of the largest flow and the smallest cut, this is what is still connected to
    /// the inside when nothing more can flow. Two trees grow from both ends, and are repaired after
    /// each path instead of being made again.
    ///
    /// # References
    ///
    /// - Y. Boykov, V. Kolmogorov (2004), *An experimental comparison of min-cut/max-flow algorithms
    ///   for energy minimization in vision*,
    ///   [doi:10.1109/TPAMI.2004.60](https://doi.org/10.1109/TPAMI.2004.60)
    /// - [Max-flow min-cut theorem](https://en.wikipedia.org/wiki/Max-flow_min-cut_theorem)
    pub fn solve(mut self) -> Vec<bool> {
        let mut active = VecDeque::new();
        for index in 0..self.wish.len() {
            if self.wish[index] != 0 {
                self.tree[index] = if self.wish[index] > 0 {
                    Tree::Inside
                } else {
                    Tree::Outside
                };
                self.parent[index] = Parent::Root;
                active.push_back(index);
            }
        }
        while let Some(index) = active.front().copied() {
            if let Some((from, step)) = self.grow(index, &mut active) {
                let orphans = self.push(from, step);
                self.adopt(orphans, &mut active);
            } else {
                active.pop_front();
            }
        }
        self.tree.iter().map(|tree| *tree == Tree::Inside).collect()
    }

    /// Adds the free neighbours of a pixel to its tree. Returns the link where it meets the other
    /// tree, from the side of the inside.
    fn grow(&mut self, index: usize, active: &mut VecDeque<usize>) -> Option<(usize, usize)> {
        let tree = self.tree[index];
        if tree == Tree::None {
            return None;
        }
        for step in 0..8 {
            if self.is_edge(index, step) || self.room(index, step, tree) == 0 {
                continue;
            }
            let other = self.neighbour(index, step);
            match self.tree[other] {
                Tree::None => {
                    self.tree[other] = tree;
                    self.parent[other] = Parent::Step(7 - step as u8);
                    active.push_back(other);
                }
                found if found == tree => {}
                _ if tree == Tree::Inside => return Some((index, step)),
                _ => return Some((other, 7 - step)),
            }
        }
        None
    }

    /// Lets as much as possible flow along the path over a link. Returns the pixels that lost the
    /// connection with their parent.
    fn push(&mut self, from: usize, step: usize) -> VecDeque<usize> {
        let to = self.neighbour(from, step);
        let mut most = self.links[from][step];
        for (start, tree) in [(from, Tree::Inside), (to, Tree::Outside)] {
            let mut at = start;
            while let Parent::Step(up) = self.parent[at] {
                let up = usize::from(up);
                let parent = self.neighbour(at, up);
                most = most.min(self.room(parent, 7 - up, tree));
                at = parent;
            }
            most = most.min(self.wish[at].abs());
        }
        let mut orphans = VecDeque::new();
        self.links[from][step] -= most;
        self.links[to][7 - step] += most;
        for (start, tree) in [(from, Tree::Inside), (to, Tree::Outside)] {
            let mut at = start;
            while let Parent::Step(up) = self.parent[at] {
                let up = usize::from(up);
                let parent = self.neighbour(at, up);
                let change = if tree == Tree::Inside { most } else { -most };
                self.links[parent][7 - up] -= change;
                self.links[at][up] += change;
                if self.room(parent, 7 - up, tree) == 0 {
                    self.parent[at] = Parent::None;
                    orphans.push_back(at);
                }
                at = parent;
            }
            self.wish[at] -= self.wish[at].signum() * most;
            if self.wish[at] == 0 {
                self.parent[at] = Parent::None;
                orphans.push_back(at);
            }
        }
        orphans
    }

    /// Finds new parents for the pixels without one, or gives them free.
    fn adopt(&mut self, mut orphans: VecDeque<usize>, active: &mut VecDeque<usize>) {
        while let Some(index) = orphans.pop_front() {
            let tree = self.tree[index];
            let steps = (0..8).filter(|step| !self.is_edge(index, *step));
            let near: Vec<usize> = steps.collect();
            let new = near.iter().copied().find(|step| {
                let other = self.neighbour(index, *step);
                self.tree[other] == tree
                    && self.room(other, 7 - step, tree) > 0
                    && self.has_root(other)
            });
            if let Some(step) = new {
                self.parent[index] = Parent::Step(step as u8);
                continue;
            }
            for step in near {
                let other = self.neighbour(index, step);
                if self.tree[other] != tree {
                    continue;
                }
                if self.room(other, 7 - step, tree) > 0 {
                    active.push_back(other);
                }
                if self.parent[other] == Parent::Step(7 - step as u8) {
                    self.parent[other] = Parent::None;
                    orphans.push_back(other);
                }
            }
            self.tree[index] = Tree::None;
        }
    }

    fn has_root(&self, mut index: usize) -> bool {
        loop {
            match self.parent[index] {
                Parent::Root => return true,
                Parent::None => return false,
                Parent::Step(up) => index = self.neighbour(index, usize::from(up)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    fn random(state: &mut u32, most: u32) -> i32 {
        *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((*state >> 8) % most) as i32
    }

    #[test]
    fn no_other_division_is_cheaper() {
        const SIZE: [usize; 2] = [4, 3];
        const COUNT: usize = SIZE[0] * SIZE[1];
        let mut state = 7;
        for _ in 0..300 {
            let wish: Vec<i32> = (0..COUNT).map(|_| random(&mut state, 21) - 10).collect();
            let costs: Vec<i32> = (0..COUNT * COUNT).map(|_| random(&mut state, 8)).collect();
            let link = |a: usize, b: usize, _| costs[a.min(b) * COUNT + a.max(b)];
            let cost = |inside: &dyn Fn(usize) -> bool| {
                let mut sum = 0;
                for (index, wish) in wish.iter().enumerate() {
                    let is_granted = inside(index) == (*wish > 0);
                    sum += if is_granted { 0 } else { wish.abs() };
                    let (x, y) = (index % SIZE[0], index / SIZE[0]);
                    for [dx, dy] in &STEPS[4..] {
                        let (nx, ny) = (x.wrapping_add_signed(*dx), y.wrapping_add_signed(*dy));
                        if nx < SIZE[0] && ny < SIZE[1] {
                            let other = ny * SIZE[0] + nx;
                            if inside(index) != inside(other) {
                                sum += link(index, other, 0);
                            }
                        }
                    }
                }
                sum
            };
            let best = (0..1_usize << COUNT).map(|set| cost(&|index| set >> index & 1 == 1));
            let found = Cut::new(SIZE[0], wish.clone(), link).solve();
            assert_eq!(cost(&|index| found[index]), best.min().unwrap());
        }
    }

    #[test]
    fn small_errors_disappear() {
        const WIDTH: usize = 40;
        let mut state = 3;
        let is_inside = |index: usize| (10..30).contains(&(index % WIDTH));
        let wish = (0..WIDTH * 40).map(|index| {
            let is_wrong = random(&mut state, 10) < 2;
            if is_inside(index) != is_wrong {
                20
            } else {
                -20
            }
        });
        let found = Cut::new(WIDTH, wish.collect(), |_, _, _| 12).solve();
        let wrong = (0..found.len()).filter(|index| found[*index] != is_inside(*index));
        let wrong = wrong.count();
        assert!(wrong < 40, "{wrong}");
    }
}
