//! Local library samples. File identity stays stable across folders and sorts.
pub struct File {
    pub name: &'static str,
    pub kind: &'static str,
    pub kb: u32,
    pub tags: [&'static str; 3],
}

impl File {
    pub fn size(&self) -> String {
        if self.kb < 1000 {
            format!("{} KB", self.kb)
        } else {
            format!("{:.1} MB", self.kb as f64 / 1000.)
        }
    }
}

pub const FILES: [File; 8] = [
    File {
        name: "Blue hour.jpg",
        kind: "Image",
        kb: 4200,
        tags: ["Coast", "Dusk", "Cover"],
    },
    File {
        name: "Field notes.txt",
        kind: "Text",
        kb: 18,
        tags: ["Notes", "Trip", "Draft"],
    },
    File {
        name: "Harbor.wav",
        kind: "Audio",
        kb: 12600,
        tags: ["Waves", "Stereo", "Raw"],
    },
    File {
        name: "Route.pdf",
        kind: "Document",
        kb: 860,
        tags: ["Map", "Trip", "Reference"],
    },
    File {
        name: "Tide pools.mp4",
        kind: "Video",
        kb: 28400,
        tags: ["Coast", "Motion", "Edit"],
    },
    File {
        name: "Canopy.jpg",
        kind: "Image",
        kb: 3800,
        tags: ["Forest", "Morning", "Green"],
    },
    File {
        name: "Rain.wav",
        kind: "Audio",
        kb: 8400,
        tags: ["Forest", "Rain", "Stereo"],
    },
    File {
        name: "Market.jpg",
        kind: "Image",
        kb: 2500,
        tags: ["City", "Street", "Day"],
    },
];

pub const FOLDERS: [(&str, &[usize]); 5] = [
    ("Coast", &[0, 1, 2, 3, 4]),
    ("Forest", &[5, 6, 1]),
    ("City", &[7, 3]),
    ("Favorites", &[0, 6, 7]),
    ("Inbox", &[]),
];

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Name,
    Kind,
    Size,
}

#[derive(Default)]
pub struct Library {
    pub folder: usize,
    pub sort: Sort,
    pub descending: bool,
    pub removed: [[bool; 3]; FILES.len()],
}

impl Library {
    pub fn sort_by(&mut self, key: Sort) {
        self.descending = self.sort == key && !self.descending;
        self.sort = key;
    }

    pub fn items(&self) -> Vec<usize> {
        let mut ids = FOLDERS[self.folder].1.to_vec();
        ids.sort_by_key(|&id| {
            let f = &FILES[id];
            match self.sort {
                Sort::Name => ("", 0, f.name),
                Sort::Kind => (f.kind, 0, f.name),
                Sort::Size => ("", f.kb, f.name),
            }
        });
        if self.descending {
            ids.reverse();
        }
        ids
    }
}

#[test]
fn ordering_and_shared_tags() {
    let mut library = Library::default();
    library.sort_by(Sort::Size);
    assert_eq!(library.items(), [1, 3, 0, 2, 4]);
    library.sort_by(Sort::Size);
    assert_eq!(library.items(), [4, 2, 0, 3, 1]);
    library.sort_by(Sort::Kind);
    assert_eq!(library.items(), [2, 3, 0, 1, 4]);
    library.removed[0][2] = true;
    library.folder = 3;
    assert!(library.items().contains(&0) && library.removed[0][2]);
    library.folder = 4;
    assert!(library.items().is_empty());
}
