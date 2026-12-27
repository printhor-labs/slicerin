//! The program on its way to a printer, shared by the interface and by the host.

use std::sync::{Arc, Mutex, PoisonError};

use slicerin_engine::{Protocol, Stream};

/// A [`Stream`] that the interface shows and the host connects with a printer.
#[derive(Debug, Clone)]
pub struct Printer(Arc<Mutex<Stream>>);

impl Printer {
    pub(crate) fn new(stream: Stream) -> Self {
        Self(Arc::new(Mutex::new(stream)))
    }

    /// Whether it is a machine without heaters, such as a laser or a mill.
    pub fn is_grbl(&self) -> bool {
        self.with(|stream| stream.protocol() == Protocol::Grbl)
    }

    /// Uses the stream. Nobody else can do so meanwhile.
    pub fn with<R>(&self, work: impl FnOnce(&mut Stream) -> R) -> R {
        // Whatever panicked, the user must still be able to stop the printer.
        work(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}
