use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Default)]
pub struct TrayState {
    recording: AtomicBool,
}

impl TrayState {
    pub fn set_recording(&self, recording: bool) {
        self.recording.store(recording, Ordering::Release);
    }

    pub fn recording(&self) -> bool {
        self.recording.load(Ordering::Acquire)
    }
}
