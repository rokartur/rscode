use super::*;
use diff::lcs_diff::{DiffChange, lcs_diff};
use std::collections::HashMap;

// Compare exact lines (including terminators), not the rendered, escaped text.
fn hunks(before: &str, after: &str) -> Vec<DiffChange> {
    let mut lines = HashMap::new();
    let mut intern = |line| {
        let next = lines.len() as i32;
        *lines.entry(line).or_insert(next)
    };
    let old: Vec<_> = before.split_inclusive('\n').map(&mut intern).collect();
    let new: Vec<_> = after.split_inclusive('\n').map(intern).collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let a = &old[prefix..old.len() - suffix];
    let b = &new[prefix..new.len() - suffix];
    // Bound worst-case LCS work for wholesale rewrites. Never omit changed bytes.
    if a.len().saturating_add(b.len()) > 4096 {
        return vec![DiffChange {
            original_start: prefix,
            original_length: a.len(),
            modified_start: prefix,
            modified_length: b.len(),
        }];
    }
    let mut changes = lcs_diff(a, b, false);
    for change in &mut changes {
        change.original_start += prefix;
        change.modified_start += prefix;
    }
    changes
}

fn span(text: &str, start: usize, len: usize) -> std::ops::Range<usize> {
    let mut lines = text.split_inclusive('\n');
    let offset: usize = lines.by_ref().take(start).map(str::len).sum();
    offset..offset + lines.take(len).map(str::len).sum::<usize>()
}

pub(in super::super) struct Preview {
    pub(super) id: String,
    pub(super) turn: Instant,
    pub(super) root: PathBuf,
    slots: Vec<usize>,
    pub(super) edit: Checkpoint,
    changes: Vec<DiffChange>,
}

impl Preview {
    pub(super) fn new(batch: &Batch, index: usize) -> Self {
        // A file may have been patched repeatedly in one turn. Review its net
        // change, but never bridge an intervening edit outside the agent.
        let selected = &batch.edits[index];
        let mut slots = vec![index];
        let (mut before, mut after) = selected.snapshots();
        for (i, edit) in batch.edits[..index].iter().enumerate().rev() {
            if edit.path() != selected.path() {
                continue;
            }
            if Some(edit.snapshots().1) != before {
                break;
            }
            before = edit.snapshots().0;
            slots.push(i);
        }
        slots.reverse();
        for (i, edit) in batch.edits.iter().enumerate().skip(index + 1) {
            if edit.path() != selected.path() {
                continue;
            }
            if edit.snapshots().0 != Some(after) {
                break;
            }
            after = edit.snapshots().1;
            slots.push(i);
        }
        let edit = Checkpoint::new(
            selected.path().into(),
            before.map(str::to_owned),
            after.into(),
        )
        .expect("net snapshots are a subset of the bounded batch");
        Self {
            id: batch.id.clone(),
            turn: batch.turn,
            root: batch.root.clone(),
            slots,
            edit,
            changes: hunks(before.unwrap_or_default(), after),
        }
    }

    pub(in super::super) fn path(&self) -> &str {
        self.edit.path()
    }
    pub(in super::super) fn count(&self) -> usize {
        self.changes.len()
    }

    pub(in super::super) fn lines(&self, index: usize) -> Vec<String> {
        let (before, after) = self.edit.snapshots();
        let before = before.unwrap_or_default();
        let Some(h) = self.changes.get(index) else {
            return vec!["No net changes.".into()];
        };
        let mut lines = vec![format!(
            "@@ -{},{} +{},{} @@",
            h.original_start + 1,
            h.original_length,
            h.modified_start + 1,
            h.modified_length
        )];
        let start = h.original_start.saturating_sub(3);
        let end = h.original_start + h.original_length;
        let until = self
            .changes
            .get(index + 1)
            .map_or(end + 3, |next| next.original_start.min(end + 3));
        let start = if index == 0 {
            start
        } else {
            let prev = self.changes[index - 1];
            start.max(prev.original_start + prev.original_length)
        };
        for (prefix, text, range) in [
            (' ', before, span(before, start, h.original_start - start)),
            (
                '-',
                before,
                span(before, h.original_start, h.original_length),
            ),
            ('+', after, span(after, h.modified_start, h.modified_length)),
            (' ', before, span(before, end, until - end)),
        ] {
            for line in text[range].split_inclusive('\n') {
                lines.push(format!(
                    "{prefix}{}",
                    line.trim_end_matches('\n').replace('\r', "\\r")
                ));
                if !line.ends_with('\n') {
                    lines.push("\\ No newline at end of file".into());
                }
            }
        }
        lines
    }

    pub(super) fn matches_batch(&self, batch: &Batch) -> bool {
        let Some(&first) = self.slots.first() else {
            return false;
        };
        if first >= batch.edits.len() {
            return false;
        }
        let current = Self::new(batch, first);
        current.slots == self.slots && current.edit == self.edit
    }

    pub(super) fn next(&self, batch: &Batch) -> usize {
        (1..=batch.edits.len())
            .map(|n| (batch.index + n) % batch.edits.len())
            .find(|i| !self.slots.contains(i))
            .unwrap_or(batch.index)
    }

    pub(super) fn decide(
        &self,
        batch: &mut Batch,
        index: usize,
        keep: bool,
        budget: usize,
    ) -> Result<(), String> {
        let h = self.changes.get(index).ok_or("Hunk no longer available")?;
        let (before, after) = self.edit.snapshots();
        let before = before.ok_or("Cannot partially restore a created file")?;
        let a = span(before, h.original_start, h.original_length);
        let b = span(after, h.modified_start, h.modified_length);
        let (mut baseline, mut current) = (before.to_owned(), after.to_owned());
        if keep {
            baseline.replace_range(a, &after[b]);
        } else {
            current.replace_range(b, &before[a]);
        }
        if baseline.len().max(current.len()) as u64 > rscode_agent::tools::MAX_FILE_BYTES {
            return Err("Partial edit exceeds the file size limit".into());
        }
        let remaining = if baseline == current {
            None
        } else {
            Some(Checkpoint::new(
                self.edit.path().into(),
                Some(baseline),
                current.clone(),
            )?)
        };
        let other: usize = batch
            .edits
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.slots.contains(i))
            .map(|(_, e)| e.bytes())
            .sum();
        if other + remaining.as_ref().map_or(0, Checkpoint::bytes) > budget {
            return Err("Partial edit exceeds review history limit".into());
        }
        // Only reject writes. Validate the entire recorded post-image under
        // the tool's edit lock, before changing any pending review state.
        if !keep {
            let restore = Checkpoint::new(self.edit.path().into(), Some(current), after.into())?;
            rscode_agent::tools::undo_edit(&batch.root, &restore)?;
        }
        let slot = self.slots.last().copied().unwrap() + 1 - self.slots.len();
        for &i in self.slots.iter().rev() {
            batch.edits.remove(i);
        }
        if let Some(edit) = remaining {
            batch.edits.insert(slot, edit);
        }
        batch.index = slot.min(batch.edits.len().saturating_sub(1));
        Ok(())
    }
}
