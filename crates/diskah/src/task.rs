use std::sync::mpsc::{Receiver, channel};
use std::thread;

use eframe::egui;

/// Work on another thread whose result the interface picks up when ready.
pub struct Task<T>(Receiver<T>);

impl<T: Send + 'static> Task<T> {
    pub fn spawn(ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            // Sending fails only if the result is no longer wanted.
            let _ = sender.send(work());
            ctx.request_repaint();
        });
        Self(receiver)
    }

    /// The result, once. `None` while still running.
    pub fn poll(&self) -> Option<T> {
        self.0.try_recv().ok()
    }
}
