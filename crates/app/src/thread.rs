//! Runs jobs in a thread, for the native window.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use slicerin_engine::Monitor;

use crate::host::{Message, Outbox};
use crate::job::{Job, JobEvent, JobRunner, RunId, work};

/// Runs each job in a thread of its own.
#[derive(Debug)]
pub struct ThreadRunner {
    outbox: Outbox,
    /// Tells the current thread to stop.
    cancelled: Arc<AtomicBool>,
}

impl ThreadRunner {
    /// Creates a runner that sends its events to `outbox`.
    pub fn new(outbox: Outbox) -> Self {
        Self {
            outbox,
            cancelled: Arc::default(),
        }
    }
}

impl JobRunner for ThreadRunner {
    fn start(&mut self, job: Job) {
        self.cancel();
        let cancelled = Arc::<AtomicBool>::default();
        self.cancelled = Arc::clone(&cancelled);
        let outbox = self.outbox.clone();
        std::thread::spawn(move || {
            let reporter = Reporter::new(job.run, |message| outbox.send(message), &cancelled);
            let event = work(&job, &reporter);
            if !cancelled.load(Ordering::Relaxed) {
                outbox.send(Message::Job(job.run, event));
            }
        });
    }

    fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// Sends the progress, but only when it is visible.
struct Reporter<'a, F> {
    run: RunId,
    send: F,
    cancelled: &'a AtomicBool,
    percent: Cell<f64>,
}

impl<'a, F: Fn(Message)> Reporter<'a, F> {
    fn new(run: RunId, send: F, cancelled: &'a AtomicBool) -> Self {
        Self {
            run,
            send,
            cancelled,
            percent: Cell::new(0.0),
        }
    }
}

impl<F: Fn(Message)> Monitor for Reporter<'_, F> {
    fn progress(&self, share: f64) {
        let percent = (share * 100.0).floor();
        if percent > self.percent.replace(percent) {
            (self.send)(Message::Job(self.run, JobEvent::Progress(share)));
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}
