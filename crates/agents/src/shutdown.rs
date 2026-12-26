//! The daemon's shutdown signal.
//!
//! `Notify::notify_waiters` wakes only who waits at that moment. An agent that
//! is in the middle of a model call would miss it, so the flag comes first and
//! every wait reads it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::Notify;

/// The flag and the wake-up of one daemon. Clones share both.
#[derive(Clone, Debug, Default)]
pub struct Shutdown {
    flag: Arc<AtomicBool>,
    wakeup: Arc<Notify>,
}

impl Shutdown {
    pub fn new(flag: Arc<AtomicBool>, wakeup: Arc<Notify>) -> Self {
        Self { flag, wakeup }
    }

    /// Set the flag, then wake everybody who waits.
    pub fn request(&self) {
        self.flag.store(true, Ordering::Relaxed);
        self.wakeup.notify_waiters();
    }

    pub fn requested(&self) -> bool {
        self.flag.load(Ordering::Relaxed)
    }

    /// Return once a shutdown is requested, at once if it was requested before.
    pub async fn wait(&self) {
        loop {
            // Created before the flag is read: from here on it hears the
            // wake-up, also when it is not polled yet.
            let wakeup = self.wakeup.notified();
            if self.requested() {
                return;
            }
            wakeup.await;
        }
    }
}

#[cfg(test)]
mod tests;
