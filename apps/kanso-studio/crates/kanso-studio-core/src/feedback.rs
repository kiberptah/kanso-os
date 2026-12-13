//! Simulated library events in delivery order.
pub const NOTICES: [(&str, &str, &str, &str); 3] = [
    (
        "image-x-generic-symbolic",
        "Coast.jpg imported",
        "Favorite",
        "Added to favorites",
    ),
    (
        "folder-symbolic",
        "Travel album shared",
        "Join",
        "Joined Travel",
    ),
    (
        "document-save-symbolic",
        "Export ready",
        "Save",
        "Saved a copy",
    ),
];

/// Reissue a pending event at the front instead of displaying it twice.
#[derive(Default)]
pub struct Inbox {
    next: usize,
    pending: Vec<usize>,
}

impl Inbox {
    pub fn notify(&mut self) -> (usize, Option<usize>) {
        let id = self.next;
        self.next = (id + 1) % NOTICES.len();
        let previous = self.pending.iter().position(|&item| item == id);
        self.dismiss(id);
        self.pending.insert(0, id);
        (id, previous)
    }

    pub fn dismiss(&mut self, id: usize) {
        self.pending.retain(|&item| item != id);
    }
}

#[test]
fn reissue_after_middle_dismissal() {
    let mut inbox = Inbox::default();
    for i in 0..3 {
        assert_eq!(inbox.notify(), (i, None));
    }
    inbox.dismiss(1);
    assert_eq!(inbox.notify(), (0, Some(1)));
    assert_eq!(inbox.notify(), (1, None));
    assert_eq!(inbox.pending, [1, 0, 2]);
}
