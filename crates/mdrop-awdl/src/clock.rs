//! Keeps our idea of the current window in step with the master.

use crate::frame::{SyncParams, WINDOWS_PER_SLOT};

/// One availability window: 16 time units of 1024 microseconds.
pub const WINDOW_US: u64 = 16 * 1024;

#[derive(Debug, Clone, Copy)]
pub struct Clock {
    /// Our clock, in microseconds, at the start of window `sequence`.
    start: i64,
    sequence: u16,
}

impl Clock {
    /// Equation 1. `received` is our clock when the frame arrived.
    pub fn from_sync(sync: &SyncParams, phy_tx: u32, target_tx: u32, received: u64) -> Self {
        let delay = i64::from(phy_tx.wrapping_sub(target_tx) as i32);
        Self {
            start: received as i64 + i64::from(sync.tx_counter) * 1024 - delay,
            sequence: next_slot(sync.sequence),
        }
    }

    pub fn sequence_at(&self, now: u64) -> u16 {
        let windows = (now as i64 - self.start).div_euclid(WINDOW_US as i64);
        self.sequence.wrapping_add(windows as u16)
    }

    /// When the next extended window starts, and its sequence number.
    pub fn next_eaw(&self, now: u64) -> (u64, u16) {
        let slot = WINDOW_US as i64 * i64::from(WINDOWS_PER_SLOT);
        let slots = (now as i64 - self.start).div_euclid(slot) + 1;
        let start = self.start + slots * slot;
        (start as u64, self.sequence.wrapping_add(slots as u16 * WINDOWS_PER_SLOT))
    }
}

fn next_slot(sequence: u16) -> u16 {
    (sequence / WINDOWS_PER_SLOT * WINDOWS_PER_SLOT).wrapping_add(WINDOWS_PER_SLOT)
}
