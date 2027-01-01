//! Shares from Explorer waiting for the page.

use crate::share::ShareItem;
use serde::Serialize;
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Share {
    pub id: u64,
    pub items: Vec<ShareItem>,
}

/// Keeps only the newest share. Measuring a big folder can take longer than the
/// user takes to share something else, so late results must be ignored.
#[derive(Default)]
pub struct ShareInbox(Mutex<State>);

#[derive(Default)]
struct State {
    newest: u64,
    waiting: Option<Share>,
}

impl ShareInbox {
    /// Call as soon as a share arrives. It makes every earlier share outdated.
    pub fn begin(&self) -> u64 {
        let mut state = self.0.lock().unwrap();
        state.newest += 1;
        state.waiting = None;
        state.newest
    }

    /// Returns false if a newer share has arrived. A share can be delivered
    /// again once its folders are measured.
    pub fn deliver(&self, id: u64, items: Vec<ShareItem>) -> bool {
        let mut state = self.0.lock().unwrap();
        if id != state.newest {
            return false;
        }
        state.waiting = Some(Share { id, items });
        true
    }

    pub fn take(&self) -> Option<Share> {
        self.0.lock().unwrap().waiting.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str) -> Vec<ShareItem> {
        crate::share::outline(&[name.into()])
    }

    #[test]
    fn a_slow_older_share_never_replaces_a_newer_one() {
        let inbox = ShareInbox::default();
        let slow = inbox.begin();
        let quick = inbox.begin();
        assert!(inbox.deliver(quick, item("photo.jpg")));
        assert!(!inbox.deliver(slow, item("huge folder")));
        let share = inbox.take().unwrap();
        assert_eq!((share.id, share.items[0].name.as_str()), (quick, "photo.jpg"));
    }

    #[test]
    fn sizes_arrive_later_under_the_same_id() {
        let inbox = ShareInbox::default();
        let id = inbox.begin();
        assert!(inbox.deliver(id, item("a")));
        assert_eq!(inbox.take().unwrap().id, id);
        assert!(inbox.take().is_none());
        assert!(inbox.deliver(id, item("a")));
        assert_eq!(inbox.take().unwrap().id, id);
    }
}
