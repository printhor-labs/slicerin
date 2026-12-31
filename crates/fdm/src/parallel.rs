//! Planning several layers at the same time, where the platform has threads.
//!
//! The layers do not depend on each other until they are put in order, so the result is the
//! same with any number of threads. In the browser there are none: the host shares the layers
//! between its workers instead.

use std::ops::Range;

use slicerin_cam::monitor::Monitor;
use slicerin_motion::Program;

use crate::plan::{PlanError, Preparation};

/// Layers that are planned together, because neighbours share part of the work.
const TOGETHER: usize = 8;

impl Preparation {
    /// Number of groups of neighbouring layers. Each group can be planned in another place.
    pub fn group_count(&self) -> usize {
        self.layer_count().div_ceil(TOGETHER)
    }

    /// The layers of a group.
    pub fn group(&self, index: usize) -> Range<usize> {
        let first = index * TOGETHER;
        first..(first + TOGETHER).min(self.layer_count())
    }
}

/// Plans all layers, one after another.
#[cfg(target_arch = "wasm32")]
pub fn run(preparation: &Preparation, monitor: &dyn Monitor) -> Result<Program, PlanError> {
    let planner = crate::layer::LayerPlanner::new(preparation);
    let layers = 0..preparation.layer_count();
    preparation.finish(
        layers.map(|index| {
            let failed = |source| PlanError::Region {
                layer: index,
                source,
            };
            planner.layer(index).map_err(failed)
        }),
        monitor,
    )
}

/// The results of a calculation for each number below `count`, with as many threads as processors.
#[cfg(not(target_arch = "wasm32"))]
pub fn map<T: Send, E: Send>(
    count: usize,
    make: impl Fn(usize) -> Result<T, E> + Sync,
) -> Result<Vec<T>, E> {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let next = AtomicUsize::new(0);
    let mut found: Vec<(usize, Result<T, E>)> = std::thread::scope(|scope| {
        let work = || {
            let numbers = std::iter::repeat_with(|| next.fetch_add(1, Ordering::Relaxed));
            let numbers = numbers.take_while(|index| *index < count);
            numbers
                .map(|index| (index, make(index)))
                .collect::<Vec<_>>()
        };
        let threads: Vec<_> = (0..threads.min(count)).map(|_| scope.spawn(work)).collect();
        let found = threads.into_iter().map(|thread| match thread.join() {
            Ok(found) => found,
            Err(panic) => std::panic::resume_unwind(panic),
        });
        found.flatten().collect()
    });
    found.sort_unstable_by_key(|(index, _)| *index);
    found.into_iter().map(|(_, result)| result).collect()
}

/// The results of a calculation for each number below `count`. There are no threads here.
#[cfg(target_arch = "wasm32")]
pub fn map<T, E>(count: usize, make: impl Fn(usize) -> Result<T, E>) -> Result<Vec<T>, E> {
    (0..count).map(make).collect()
}

/// Plans all layers with as many threads as processors, while this one puts them in order.
///
/// # References
///
/// - [Producer–consumer problem](https://en.wikipedia.org/wiki/Producer%E2%80%93consumer_problem)
#[cfg(not(target_arch = "wasm32"))]
pub fn run(preparation: &Preparation, monitor: &dyn Monitor) -> Result<Program, PlanError> {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Duration;

    let groups = preparation.group_count();
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let (next, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    let (sender, receiver) = channel();
    std::thread::scope(|scope| {
        for _ in 0..threads.min(groups) {
            let (sender, next, stop) = (sender.clone(), &next, &stop);
            scope.spawn(move || {
                let go_on = || !stop.load(Ordering::Relaxed);
                loop {
                    let group = next.fetch_add(1, Ordering::Relaxed);
                    if group >= groups || !go_on() {
                        break;
                    }
                    let plans = preparation.plan_layers(preparation.group(group), &go_on);
                    if sender.send((group, plans)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
        let mut early = BTreeMap::new();
        let in_order = (0..groups).flat_map(|group| {
            let plans = loop {
                if let Some(plans) = early.remove(&group) {
                    break plans;
                }
                match receiver.recv_timeout(Duration::from_millis(50)) {
                    Ok((found, plans)) => drop(early.insert(found, plans)),
                    Err(RecvTimeoutError::Timeout) if !monitor.is_cancelled() => {}
                    // A thread that panicked makes this function panic at the end.
                    Err(_) => break Err(PlanError::Cancelled),
                }
            };
            let plans: Vec<_> = match plans {
                Ok(plans) => plans.into_iter().map(Ok).collect(),
                Err(error) => vec![Err(error)],
            };
            plans
        });
        let program = preparation.finish(in_order, monitor);
        stop.store(true, Ordering::Relaxed);
        program
    })
}
