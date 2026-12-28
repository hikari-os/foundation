// SPDX-License-Identifier: MPL-2.0

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

/// The lanes, by stream. `K` identifies a stream, and each waiting `T` is
/// filed under an id.
pub struct Lanes<K, T> {
    lanes: HashMap<K, VecDeque<(usize, T)>>,
}

impl<K: Hash + Eq, T: Clone> Lanes<K, T> {
    pub fn new() -> Self {
        Lanes {
            lanes: HashMap::new(),
        }
    }

    /// Queues `item`, identified by `id`, on its lane. Returns true if the
    /// lane was idle, which makes the item the head, to be started now.
    pub fn enter(&mut self, key: K, id: usize, item: T) -> bool {
        let lane = self.lanes.entry(key).or_default();
        lane.push_back((id, item));
        lane.len() == 1
    }

    /// Whether `id` is at the head of its lane, which means it is in
    /// flight.
    pub fn is_head(&self, key: &K, id: usize) -> bool {
        self.lanes
            .get(key)
            .is_some_and(|lane| lane.front().is_some_and(|(head, _)| *head == id))
    }

    /// Takes `id` off its lane if it is still waiting behind the head.
    pub fn withdraw_waiting(&mut self, key: &K, id: usize) -> Option<T> {
        let lane = self.lanes.get_mut(key)?;
        let at = lane.iter().skip(1).position(|(i, _)| *i == id)? + 1;
        lane.remove(at).map(|(_, item)| item)
    }

    /// Removes `id` from its lane once it has completed. If it was the
    /// head, returns the item that should start next.
    pub fn leave(&mut self, key: &K, id: usize) -> Option<T> {
        let lane = self.lanes.get_mut(key)?;
        let was_head = lane.front().is_some_and(|(head, _)| *head == id);
        if was_head {
            lane.pop_front();
        } else if let Some(at) = lane.iter().position(|(i, _)| *i == id) {
            lane.remove(at);
        }
        let next = if was_head {
            lane.front().map(|(_, item)| item.clone())
        } else {
            None
        };
        if lane.is_empty() {
            self.lanes.remove(key);
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_head_starts_and_the_rest_wait_in_order() {
        let mut lanes = Lanes::new();
        assert!(lanes.enter(1, 10, "a"));
        assert!(!lanes.enter(1, 11, "b"));
        assert!(!lanes.enter(1, 12, "c"));
        assert!(lanes.enter(2, 20, "other stream"));
        assert!(lanes.is_head(&1, 10));
        assert!(!lanes.is_head(&1, 11));
        assert_eq!(lanes.leave(&1, 10), Some("b"));
        assert_eq!(lanes.leave(&1, 11), Some("c"));
        assert_eq!(lanes.leave(&1, 12), None);
        // The lane is empty again, so the next request starts at once.
        assert!(lanes.enter(1, 13, "d"));
    }

    #[test]
    fn a_waiting_request_can_be_withdrawn_but_not_the_head() {
        let mut lanes = Lanes::new();
        lanes.enter(1, 10, "a");
        lanes.enter(1, 11, "b");
        lanes.enter(1, 12, "c");
        assert_eq!(lanes.withdraw_waiting(&1, 10), None);
        assert_eq!(lanes.withdraw_waiting(&1, 11), Some("b"));
        assert_eq!(lanes.withdraw_waiting(&1, 11), None);
        assert_eq!(lanes.leave(&1, 10), Some("c"));
    }

    #[test]
    fn a_cancelled_head_hands_over_to_the_next() {
        let mut lanes = Lanes::new();
        lanes.enter(1, 10, "a");
        lanes.enter(1, 11, "b");
        // When the cancelled head's completion (-ECANCELED) arrives, "b"
        // has to start.
        assert_eq!(lanes.leave(&1, 10), Some("b"));
        assert!(lanes.is_head(&1, 11));
    }

    #[test]
    fn leaving_a_request_that_is_not_queued_changes_nothing() {
        let mut lanes: Lanes<i32, &str> = Lanes::new();
        assert_eq!(lanes.leave(&1, 10), None);
        lanes.enter(1, 10, "a");
        assert_eq!(lanes.leave(&1, 99), None);
        assert!(lanes.is_head(&1, 10));
    }
}
