//! How a running job reports back, and how it is told to stop.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

#[derive(Default)]
pub struct Progress {
    cancelled: AtomicBool,
    thousandths: AtomicU32,
}

impl Progress {
    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Relaxed)
    }

    /// The share done, from 0 to 1.
    pub fn share(&self) -> f32 {
        self.thousandths.load(Relaxed) as f32 / 1000.0
    }

    /// Records the share done. An error means the job has to stop.
    pub fn report(&self, share: f64) -> io::Result<()> {
        self.thousandths.store((share * 1000.0) as u32, Relaxed);
        if self.is_cancelled() {
            Err(io::ErrorKind::Interrupted.into())
        } else {
            Ok(())
        }
    }
}
