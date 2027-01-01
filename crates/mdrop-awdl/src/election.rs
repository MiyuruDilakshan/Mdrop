//! Chooses whose clock to follow.

use crate::clock::WINDOW_US;
use crate::Mac;

/// A master that is silent this long is gone.
const MASTER_TIMEOUT_US: u64 = 96 * WINDOW_US;
const WEAKEST_SIGNAL_DBM: i8 = -65;
/// Extra tolerance for the current master, so we don't flip between two.
const CURRENT_MASTER_BONUS_DB: i8 = 5;

pub struct Election {
    own: Mac,
    own_metric: u32,
    following: Option<Following>,
}

struct Following {
    peer: Mac,
    master: Mac,
    metric: u32,
    heard: u64,
}

impl Election {
    pub fn new(own: Mac, own_metric: u32) -> Self {
        Self { own, own_metric, following: None }
    }

    /// Takes in one frame from `peer`. Returns true if its timing should be used.
    pub fn heard(
        &mut self,
        peer: Mac,
        master: Mac,
        metric: u32,
        path: &[Mac],
        signal_dbm: i8,
        now: u64,
    ) -> bool {
        self.drop_silent(now);
        let is_current = self.following.as_ref().is_some_and(|f| f.peer == peer);
        let bonus = if is_current { CURRENT_MASTER_BONUS_DB } else { 0 };
        if signal_dbm < WEAKEST_SIGNAL_DBM - bonus || master == self.own || path.contains(&self.own) {
            return false;
        }
        let best = match &self.following {
            Some(f) => (f.metric, f.master),
            None => (self.own_metric, self.own),
        };
        if !is_current && (metric, master) <= best {
            return false;
        }
        if is_current && (metric, master) <= (self.own_metric, self.own) {
            self.following = None;
            return false;
        }
        self.following = Some(Following { peer, master, metric, heard: now });
        true
    }

    pub fn master(&mut self, now: u64) -> Mac {
        self.drop_silent(now);
        self.following.as_ref().map_or(self.own, |f| f.master)
    }

    fn drop_silent(&mut self, now: u64) {
        if self.following.as_ref().is_some_and(|f| now.saturating_sub(f.heard) > MASTER_TIMEOUT_US) {
            self.following = None;
        }
    }
}
