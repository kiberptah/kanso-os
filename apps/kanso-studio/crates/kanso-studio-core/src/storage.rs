//! Deterministic sample files. No paths are read from the host.
pub const DRIVES: [(&str, &str, u32); 3] = [
    ("System SSD", "/", 512),
    ("Media HDD", "/mnt/media", 2000),
    ("USB drive", "/run/media/kanso/Travel", 128),
];
pub const TYPES: [(&str, &str); 6] = [
    ("Disk images", "iso"),
    ("Video", "mkv"),
    ("Archives", "zst"),
    ("Photos", "jpg"),
    ("Audio", "flac"),
    ("Data", "bin"),
];

pub struct Entry {
    pub path: String,
    pub mb: u32,
    pub kind: Option<usize>,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
}

impl Entry {
    pub fn name(&self) -> &str {
        if self.path == "/" {
            "/"
        } else {
            self.path.rsplit('/').next().unwrap()
        }
    }
    pub fn size(&self) -> String {
        if self.mb < 1000 {
            format!("{} MB", self.mb)
        } else {
            format!("{:.1} GB", self.mb as f64 / 1000.)
        }
    }
}

// Folder, file stem, type, file count and total MB.
type Batch = (&'static str, &'static str, usize, u32, u32);
const SAMPLES: [&[Batch]; 3] = [
    &[
        ("home/kanso/Games/Orbit", "world", 5, 18, 88000),
        ("home/kanso/Games/Orbit", "soundtrack", 4, 45, 4000),
        ("home/kanso/Videos", "Expedition", 1, 9, 72000),
        ("home/kanso/Projects/kanso-os/build", "kanso", 0, 6, 36000),
        (
            "home/kanso/Projects/kanso-os/build",
            "packages",
            2,
            15,
            12000,
        ),
        ("home/kanso/Downloads", "backup", 2, 12, 28000),
        ("home/kanso/Pictures/Coast", "coast", 3, 124, 4000),
        ("var/cache/pacman/pkg", "package", 2, 54, 24000),
        ("usr/lib", "runtime", 5, 70, 52000),
    ],
    &[
        ("Films/Documentaries", "Mountains", 1, 24, 440000),
        ("Films/Concerts", "Live", 1, 40, 380000),
        ("Music/Studio", "Mix", 4, 110, 18000),
        ("Photos/2026", "Autumn", 3, 180, 5000),
        ("Backups/Work", "work", 2, 16, 240000),
        ("Backups/System", "system", 0, 8, 96000),
    ],
    &[
        ("Trips/Iceland", "Glacier", 3, 144, 3600),
        ("Trips/Iceland", "Reykjavik", 1, 8, 24000),
        ("Trips/Japan", "Kyoto", 3, 105, 2200),
        ("Music", "Travel", 4, 84, 4200),
        ("Installers", "rescue", 0, 4, 16000),
        ("Documents/Archives", "records", 2, 10, 5000),
    ],
];

pub fn sample(drive: usize, by_type: bool) -> Vec<Entry> {
    let root = DRIVES[drive].1;
    let mut entries = vec![Entry {
        path: root.into(),
        mb: 0,
        kind: None,
        parent: None,
        children: vec![],
    }];
    for &(dir, stem, kind, count, total) in SAMPLES[drive] {
        let mut parent = 0;
        let mut path = if by_type {
            "File types".to_string()
        } else {
            root.trim_end_matches('/').to_string()
        };
        let (category, ext) = TYPES[kind];
        for part in if by_type { category } else { dir }.split('/') {
            path.push('/');
            path.push_str(part);
            parent = entries[parent]
                .children
                .iter()
                .copied()
                .find(|&i| entries[i].path == path)
                .unwrap_or_else(|| {
                    let id = entries.len();
                    entries.push(Entry {
                        path: path.clone(),
                        mb: 0,
                        kind: None,
                        parent: Some(parent),
                        children: vec![],
                    });
                    entries[parent].children.push(id);
                    id
                });
        }
        let mut remaining = total;
        for i in 1..=count {
            let mb = if i == count {
                remaining
            } else {
                1 + (total - count) * (count + 1 - i) * 2 / (count * (count + 1))
            };
            remaining -= mb;
            let id = entries.len();
            entries.push(Entry {
                path: format!("{}/{dir}/{stem}-{i:03}.{ext}", root.trim_end_matches('/')),
                mb,
                kind: Some(kind),
                parent: Some(parent),
                children: vec![],
            });
            entries[parent].children.push(id);
        }
    }
    for i in (0..entries.len()).rev() {
        let mut children = std::mem::take(&mut entries[i].children);
        children.sort_by_key(|&j| std::cmp::Reverse(entries[j].mb));
        entries[i].children = children;
        if let Some(p) = entries[i].parent {
            entries[p].mb += entries[i].mb;
        }
    }
    entries
}

#[derive(Clone, Copy)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub fn layout(entries: &[Entry], root: usize, frame: Rect) -> Vec<(usize, Rect)> {
    fn split(data: &[Entry], ids: &[usize], sum: u32, r: Rect, out: &mut Vec<(usize, Rect)>) {
        if let [id] = ids {
            let e = &data[*id];
            if e.children.is_empty() {
                out.push((*id, r));
            } else {
                split(data, &e.children, e.mb, r, out);
            }
            return;
        }
        let mut left = data[ids[0]].mb;
        let mut n = 1;
        while n + 1 < ids.len() && 2 * left + data[ids[n]].mb < sum {
            left += data[ids[n]].mb;
            n += 1;
        }
        let ratio = left as f64 / sum as f64;
        let (mut a, mut b) = (r, r);
        if r.w >= r.h {
            a.w *= ratio;
            b.x += a.w;
            b.w -= a.w;
        } else {
            a.h *= ratio;
            b.y += a.h;
            b.h -= a.h;
        }
        split(data, &ids[..n], left, a, out);
        split(data, &ids[n..], sum - left, b, out);
    }
    let mut tiles = vec![];
    split(entries, &[root], entries[root].mb, frame, &mut tiles);
    tiles
}

#[test]
fn drives_preserve_files_and_area() {
    for (i, (_, mount, capacity)) in DRIVES.iter().enumerate() {
        let mut previous = vec![];
        for mode in [false, true] {
            let data = sample(i, mode);
            assert!(data[0].mb < capacity * 1000);
            let mut files = vec![];
            for (id, r) in layout(
                &data,
                0,
                Rect {
                    x: 0.,
                    y: 0.,
                    w: 1.,
                    h: 1.,
                },
            ) {
                let e = &data[id];
                assert!(e.kind.is_some() && e.path.starts_with(mount) && e.mb > 0);
                assert!((r.w * r.h - e.mb as f64 / data[0].mb as f64).abs() < 1e-9);
                files.push((e.path.clone(), e.mb));
            }
            files.sort();
            assert!(files.len() > 200);
            if mode {
                assert_eq!(files, previous);
            }
            previous = files;
        }
    }
}
