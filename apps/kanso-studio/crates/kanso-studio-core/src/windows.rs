//! Separate navigation and edit histories for the in-memory cover editor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Folder {
    Pictures,
    Trips,
    Coast,
    Peaks,
    Favorites,
}

use Folder::*;

impl Folder {
    pub fn name(self) -> &'static str {
        match self {
            Pictures => "Pictures",
            Trips => "Trips",
            Coast => "Coast",
            Peaks => "Peaks",
            Favorites => "Favorites",
        }
    }

    pub fn path(self) -> &'static [Self] {
        match self {
            Pictures => &[Pictures],
            Trips => &[Pictures, Trips],
            Coast => &[Pictures, Trips, Coast],
            Peaks => &[Pictures, Trips, Peaks],
            Favorites => &[Pictures, Favorites],
        }
    }

    pub fn children(self) -> &'static [Self] {
        match self {
            Pictures => &[Trips, Favorites],
            Trips => &[Coast, Peaks],
            _ => &[],
        }
    }

    pub fn photos(self) -> &'static [usize] {
        match self {
            Coast => &[0, 1, 2, 3],
            Peaks => &[4, 5, 6, 7],
            Favorites => &[2, 5, 0, 7],
            _ => &[],
        }
    }
}

pub const PHOTOS: [(&str, &str); 8] = [
    ("Blue hour", "4.2 MB"),
    ("High tide", "3.6 MB"),
    ("Last light", "5.1 MB"),
    ("Moonrise", "2.8 MB"),
    ("First snow", "6.2 MB"),
    ("Alpine glow", "4.8 MB"),
    ("Pine ridge", "3.5 MB"),
    ("North star", "4.1 MB"),
];

pub struct History<T> {
    entries: Vec<T>,
    index: usize,
}

impl<T: Copy + PartialEq> History<T> {
    pub fn new(value: T) -> Self {
        Self {
            entries: vec![value],
            index: 0,
        }
    }

    pub fn current(&self) -> T {
        self.entries[self.index]
    }

    pub fn push(&mut self, value: T) {
        if self.current() != value {
            self.entries.truncate(self.index + 1);
            self.entries.push(value);
            self.index += 1;
        }
    }

    pub fn can_step(&self, delta: isize) -> bool {
        self.index
            .checked_add_signed(delta)
            .is_some_and(|i| i < self.entries.len())
    }

    pub fn step(&mut self, delta: isize) {
        if self.can_step(delta) {
            self.index = self.index.checked_add_signed(delta).unwrap();
        }
    }
}

pub struct Album {
    pub location: History<Folder>,
    pub cover: History<usize>,
}

impl Default for Album {
    fn default() -> Self {
        let mut location = History::new(Pictures);
        location.push(Trips);
        location.push(Coast);
        Self {
            location,
            cover: History::new(2),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branching_navigation_preserves_edits() {
        let mut album = Album::default();
        album.cover.push(0);
        album.location.step(-1);
        assert_eq!(album.location.current(), Trips);
        album.location.push(Peaks);
        assert!(!album.location.can_step(1));
        assert_eq!(album.cover.current(), 0);
        album.cover.step(-1);
        album.cover.push(2);
        assert!(album.cover.can_step(1));
        album.cover.step(1);
        assert_eq!(album.cover.current(), 0);
        assert_eq!(album.location.current(), Peaks);
    }

    #[test]
    fn all_paths_and_photos_are_reachable() {
        fn visit(folder: Folder, seen: &mut [bool]) {
            assert_ne!(folder.photos().is_empty(), folder.children().is_empty());
            for &id in folder.photos() {
                seen[id] = true;
            }
            for &child in folder.children() {
                assert_eq!(child.path().split_last(), Some((&child, folder.path())));
                visit(child, seen);
            }
        }
        let mut seen = [false; PHOTOS.len()];
        visit(Pictures, &mut seen);
        assert!(seen.into_iter().all(|v| v));
    }
}
