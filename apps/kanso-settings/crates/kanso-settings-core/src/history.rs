/// Bounded, per-page undo/redo history stack.
///
/// Stores snapshots of a settings page's state so changes can be stepped backward
/// (`Ctrl+Z`) and forward (`Ctrl+Shift+Z` / `Ctrl+Y`) cleanly within the currently
/// open menu, and reset whenever the menu is switched or reopened.
#[derive(Debug, Clone)]
pub struct UndoStack<T> {
    entries: Vec<T>,
    cursor: usize,
    max_len: usize,
}

impl<T: Clone + PartialEq> UndoStack<T> {
    pub fn new(initial: T) -> Self {
        Self::with_capacity(initial, 100)
    }

    pub fn with_capacity(initial: T, max_len: usize) -> Self {
        let cap = max_len.max(2);
        Self {
            entries: vec![initial],
            cursor: 0,
            max_len: cap,
        }
    }

    pub fn current(&self) -> &T {
        &self.entries[self.cursor]
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor + 1 < self.entries.len()
    }

    /// Records a new state snapshot, discarding any redo branch ahead of the cursor.
    /// Returns `true` if the state differed from the current entry and was recorded.
    pub fn record(&mut self, next: T) -> bool {
        if self.entries[self.cursor] == next {
            return false;
        }
        self.entries.truncate(self.cursor + 1);
        self.entries.push(next);
        if self.entries.len() > self.max_len {
            let overflow = self.entries.len() - self.max_len;
            self.entries.drain(0..overflow);
        }
        self.cursor = self.entries.len() - 1;
        true
    }

    /// Steps one entry backward and returns the restored snapshot, if available.
    pub fn undo(&mut self) -> Option<T> {
        if !self.can_undo() {
            return None;
        }
        self.cursor -= 1;
        Some(self.entries[self.cursor].clone())
    }

    /// Steps one entry forward and returns the restored snapshot, if available.
    pub fn redo(&mut self) -> Option<T> {
        if !self.can_redo() {
            return None;
        }
        self.cursor += 1;
        Some(self.entries[self.cursor].clone())
    }

    /// Clears all undo/redo history and anchors the stack at `current`.
    pub fn reset(&mut self, current: T) {
        self.entries.clear();
        self.entries.push(current);
        self.cursor = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_redo_branching_and_reset() {
        let mut h = UndoStack::new(10);
        assert!(!h.can_undo());
        assert!(!h.can_redo());
        assert!(!h.record(10));

        assert!(h.record(20));
        assert!(h.record(30));
        assert!(h.can_undo());
        assert!(!h.can_redo());

        assert_eq!(h.undo(), Some(20));
        assert!(h.can_undo());
        assert!(h.can_redo());
        assert_eq!(h.undo(), Some(10));
        assert!(!h.can_undo());
        assert_eq!(h.undo(), None);

        assert_eq!(h.redo(), Some(20));
        // Recording after undo truncates the stale redo branch (30)
        assert!(h.record(25));
        assert!(!h.can_redo());
        assert_eq!(h.redo(), None);
        assert_eq!(h.undo(), Some(20));

        h.reset(99);
        assert_eq!(*h.current(), 99);
        assert!(!h.can_undo());
        assert!(!h.can_redo());
    }

    #[test]
    fn respects_max_capacity() {
        let mut h = UndoStack::with_capacity(0, 3);
        h.record(1);
        h.record(2);
        h.record(3);
        // Retained entries: [1, 2, 3]
        assert_eq!(h.undo(), Some(2));
        assert_eq!(h.undo(), Some(1));
        assert_eq!(h.undo(), None);
    }
}
