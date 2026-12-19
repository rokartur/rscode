use std::collections::{HashMap, VecDeque};

/// Maximum number of inactive session drafts retained at once.
pub const MAX_SAVED: usize = 50;

/// Live input state plus a bounded LRU set of drafts for other sessions,
/// e.g. per-workspace buffers in a GPUI app.
pub struct DraftStore<T: Default> {
    saved: HashMap<String, T>,
    order: VecDeque<String>, // keys of `saved`, least recently used first
    current: Option<String>,
}

impl<T: Default> Default for DraftStore<T> {
    fn default() -> Self {
        Self {
            saved: HashMap::new(),
            order: VecDeque::new(),
            current: None,
        }
    }
}

impl<T: Default> DraftStore<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Id of the active session, if it is a tracked one.
    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// Number of drafts held for inactive sessions (never above [`MAX_SAVED`]).
    pub fn saved_len(&self) -> usize {
        self.saved.len()
    }

    /// Whether a draft is saved for `id`.
    pub fn contains(&self, id: &str) -> bool {
        self.saved.contains_key(id)
    }

    /// Make `target` (or no session for `None`) active: the outgoing draft is
    /// stashed under the previous id, and the incoming one is moved out of the
    /// saved map, falling back to `T::default()`. Switching to the id that is
    /// already active leaves `active` untouched.
    pub fn switch(&mut self, target: Option<&str>, active: &mut T) {
        if self.current.as_deref() == target {
            return;
        }
        let outgoing = self.current.take().map(|id| (id, std::mem::take(active)));
        if let Some(id) = target {
            *active = self.saved.remove(id).unwrap_or_default();
            self.order.retain(|k| k.as_str() != id);
            self.current = Some(id.to_owned());
        }
        if let Some((id, draft)) = outgoing {
            self.saved.insert(id.clone(), draft);
            self.order.retain(|k| k != &id);
            self.order.push_back(id);
            while self.saved.len() > MAX_SAVED {
                let Some(victim) = self.order.pop_front() else {
                    break;
                };
                self.saved.remove(&victim);
            }
        }
    }

    /// Drop the saved draft for `id`. If `id` is active, `active` keeps its
    /// content but the store stops tracking it, so it is not stashed again.
    pub fn forget(&mut self, id: &str) {
        self.saved.remove(id);
        self.order.retain(|k| k != id);
        if self.current.as_deref() == Some(id) {
            self.current = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Store = DraftStore<u32>;

    #[test]
    fn default_is_empty_and_none_switch_is_noop() {
        let mut s = Store::default();
        let mut active = 7;
        assert_eq!((s.current(), s.saved_len()), (None, 0));
        s.switch(None, &mut active);
        assert_eq!((active, s.saved_len()), (7, 0));
    }

    #[test]
    fn switch_stashes_outgoing_and_restores_incoming() {
        let mut s = Store::new();
        let mut active = 0;
        s.switch(Some("a"), &mut active);
        assert_eq!((s.current(), active), (Some("a"), 0));
        active = 11;
        s.switch(Some("b"), &mut active);
        assert_eq!((s.current(), active), (Some("b"), 0));
        assert!(s.contains("a") && !s.contains("b"));
        active = 22;
        s.switch(Some("a"), &mut active);
        assert_eq!((s.current(), active), (Some("a"), 11));
        assert!(s.contains("b") && !s.contains("a"));
        s.switch(None, &mut active);
        assert_eq!((s.current(), active), (None, 0));
        assert!(s.contains("a") && s.contains("b"));
        s.switch(Some("b"), &mut active);
        assert_eq!(active, 22);
        assert!(s.contains("a") && !s.contains("b"));
    }

    #[test]
    fn same_id_leaves_active_untouched() {
        let mut s = Store::new();
        let mut active = 0;
        s.switch(Some("a"), &mut active);
        active = 5;
        s.switch(Some("a"), &mut active);
        assert_eq!((s.current(), active, s.saved_len()), (Some("a"), 5, 0));
    }

    #[test]
    fn forget_drops_saved_draft() {
        let mut s = Store::new();
        let mut active = 0;
        s.switch(Some("a"), &mut active);
        active = 9;
        s.switch(Some("b"), &mut active);
        s.forget("a");
        assert_eq!((s.contains("a"), s.saved_len()), (false, 0));
        s.switch(Some("a"), &mut active);
        assert_eq!(active, 0);
        assert!(s.contains("b"));
        s.forget("a");
        assert_eq!(s.current(), None);
        s.switch(Some("b"), &mut active);
        assert_eq!((s.current(), active), (Some("b"), 0));
        assert!(s.contains("a") == false && s.contains("b") == false);
    }

    #[test]
    fn keeps_only_fifty_most_recent_sessions() {
        let mut s = Store::new();
        let mut active = 0;
        for i in 0..60u32 {
            s.switch(Some(&i.to_string()), &mut active);
            active = i + 100;
        }
        assert_eq!((s.current(), s.saved_len()), (Some("59"), MAX_SAVED));
        assert!(s.contains("9") && !s.contains("8"));
        s.switch(Some("9"), &mut active);
        assert_eq!((active, s.saved_len()), (109, MAX_SAVED));
        assert!(s.contains("59") && !s.contains("8"));
        s.switch(Some("8"), &mut active);
        assert_eq!((active, s.saved_len()), (0, MAX_SAVED));
        assert!(s.contains("9") && s.contains("59") && !s.contains("8"));
    }
}
