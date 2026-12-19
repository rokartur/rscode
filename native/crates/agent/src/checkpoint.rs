use std::collections::VecDeque;

pub const MAX_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    path: String,
    before: Option<String>,
    after: String,
    bytes: usize,
}

impl Checkpoint {
    pub fn new(path: String, before: Option<String>, after: String) -> Result<Self, String> {
        let bytes = path
            .len()
            .checked_add(before.as_deref().map_or(0, str::len))
            .and_then(|n| n.checked_add(after.len()))
            .ok_or_else(|| "checkpoint size overflow".to_string())?;
        if bytes > MAX_BYTES {
            return Err(format!("checkpoint exceeds {MAX_BYTES} bytes"));
        }
        Ok(Self {
            path,
            before,
            after,
            bytes,
        })
    }

    pub fn restore_if_unchanged(&self, current: &str) -> Result<Option<&str>, String> {
        if current == self.after {
            Ok(self.before.as_deref())
        } else {
            Err(format!("checkpoint conflict at {}", self.path))
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// Local review only; snapshots must never enter the model transcript.
    pub fn snapshots(&self) -> (Option<&str>, &str) {
        (self.before.as_deref(), &self.after)
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[derive(Debug, Default)]
pub struct History {
    entries: VecDeque<Checkpoint>,
    total: usize,
}

impl History {
    pub fn push(&mut self, checkpoint: Checkpoint) {
        let bytes = checkpoint.bytes;
        if bytes > MAX_BYTES {
            return;
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= MAX_ENTRIES || self.total.saturating_add(bytes) > MAX_BYTES)
        {
            if let Some(old) = self.entries.pop_front() {
                self.total = self.total.saturating_sub(old.bytes);
            }
        }
        if self.entries.len() < MAX_ENTRIES && self.total.saturating_add(bytes) <= MAX_BYTES {
            self.total += bytes;
            self.entries.push_back(checkpoint);
        }
    }

    pub fn latest(&self) -> Option<&Checkpoint> {
        self.entries.back()
    }

    pub fn pop(&mut self) -> Option<Checkpoint> {
        let checkpoint = self.entries.pop_back()?;
        self.total = self.total.saturating_sub(checkpoint.bytes);
        Some(checkpoint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp(path: &str, before: Option<&str>, after: &str) -> Checkpoint {
        Checkpoint::new(path.into(), before.map(Into::into), after.into()).unwrap()
    }

    #[test]
    fn created_restores_none_only_if_unchanged() {
        let c = cp("new.txt", None, "hello");
        assert_eq!(c.path(), "new.txt");
        assert_eq!(c.bytes(), 12);
        assert_eq!(c.restore_if_unchanged("hello").unwrap(), None);
        assert!(c.restore_if_unchanged("hellp").is_err());
    }

    #[test]
    fn modified_restores_before_only_if_unchanged() {
        let c = cp("a", Some("old"), "new");
        assert_eq!(c.bytes(), 7);
        assert_eq!(c.restore_if_unchanged("new").unwrap(), Some("old"));
        assert!(c.restore_if_unchanged("newer").is_err());
        assert!(c.restore_if_unchanged("").is_err());
    }

    #[test]
    fn rejects_individually_oversized() {
        let large = "x".repeat(MAX_BYTES + 1);
        let err = Checkpoint::new("p".into(), None, large).unwrap_err();
        assert!(err.contains("exceeds"));
    }

    #[test]
    fn history_is_lifo_and_bounded_to_32_entries() {
        let mut h = History::default();
        for i in 0..40 {
            h.push(cp(&format!("p{i}"), None, &format!("v{i}")));
        }
        assert_eq!(h.latest().map(|c| c.path()), Some("p39"));
        let mut count = 0;
        while let Some(c) = h.pop() {
            count += 1;
            if count == 1 {
                assert_eq!(c.path(), "p39");
            }
            assert!(count <= MAX_ENTRIES);
        }
        assert_eq!(count, MAX_ENTRIES);
        assert!(h.latest().is_none());
    }

    #[test]
    fn history_evicts_oldest_to_stay_within_byte_budget() {
        let mut h = History::default();
        let half = "z".repeat(MAX_BYTES / 2);
        for i in 0..4 {
            h.push(Checkpoint::new(format!("p{i}"), None, half.clone()).unwrap());
        }
        assert_eq!(h.latest().map(|c| c.path()), Some("p3"));
        assert_eq!(h.pop().unwrap().path(), "p3");
        assert!(h.pop().is_none());
    }
}
