//! Linux metadata scan and a bounded, lazy presentation index.
mod scan;
pub use scan::{read_scan, scan, write_scan, Progress, Removal};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub const TYPES: [&str; 6] = [
    "Disk images",
    "Video",
    "Archives",
    "Images",
    "Audio",
    "Other",
];
fn classify(name: &Path) -> usize {
    match name
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
        .as_str()
    {
        "iso" | "img" | "qcow2" | "vdi" | "vmdk" => 0,
        "mp4" | "mkv" | "avi" | "webm" | "mov" | "m4v" => 1,
        "zip" | "tar" | "gz" | "xz" | "tgz" | "zst" | "rar" | "7z" | "bz2" => 2,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "svg" | "heic" | "avif" => 3,
        "mp3" | "flac" | "wav" | "aac" | "opus" | "ogg" => 4,
        _ => 5,
    }
}
pub fn size(bytes: u64) -> String {
    for (scale, unit) in [
        (1_000_000_000_000, "TB"),
        (1_000_000_000, "GB"),
        (1_000_000, "MB"),
        (1_000, "KB"),
    ] {
        if bytes >= scale {
            return format!("{:.1} {unit}", bytes as f64 / scale as f64);
        }
    }
    format!("{bytes} B")
}

#[derive(Default)]
pub struct Node {
    pub name: OsString,
    pub bytes: u64,
    pub kind: Option<usize>,
    pub children: Vec<usize>,
    identity: Option<scan::FileId>,
    parent: usize,
    // Location in the directory tree and in the file-type index, respectively.
    view_parent: [usize; 2],
}
#[derive(Default)]
pub struct Index {
    pub nodes: Vec<Node>,
    pub skipped: u64,
    pub files: usize,
    pub types: usize,
    physical: usize,
}
impl Index {
    fn push(&mut self, parent: usize, name: OsString, bytes: u64, identity: Option<scan::FileId>) {
        let id = self.nodes.len();
        let kind = identity.is_some().then(|| classify(Path::new(&name)));
        self.nodes.push(Node {
            name,
            bytes,
            kind,
            identity,
            parent,
            view_parent: [parent, 0],
            ..Default::default()
        });
        if id != 0 {
            self.nodes[parent].children.push(id);
        }
    }
    pub fn path(&self, mut id: usize) -> PathBuf {
        if id >= self.physical {
            return PathBuf::from(&self.nodes[id].name);
        }
        let mut parts = vec![];
        while id != 0 {
            parts.push(&self.nodes[id].name);
            id = self.nodes[id].parent;
        }
        let mut path = PathBuf::from(&self.nodes[0].name);
        path.extend(parts.into_iter().rev());
        path
    }
    pub fn parent(&self, id: usize, types: bool) -> usize {
        self.nodes[id].view_parent[types as usize]
    }
    fn group(&mut self, name: String, children: Vec<usize>, mode: usize) -> usize {
        let id = self.nodes.len();
        let mut bytes = 0u64;
        for &child in &children {
            self.nodes[child].view_parent[mode] = id;
            bytes = bytes.saturating_add(self.nodes[child].bytes);
        }
        self.nodes.push(Node {
            name: name.into(),
            children,
            bytes,
            ..Default::default()
        });
        id
    }
    // Do not materialize millions of GTK rows for one extension or a flat cache.
    fn order(&mut self, id: usize, mode: usize) {
        let mut ids = std::mem::take(&mut self.nodes[id].children);
        ids.sort_unstable_by(|&a, &b| {
            self.nodes[b]
                .bytes
                .cmp(&self.nodes[a].bytes)
                .then_with(|| self.nodes[a].name.cmp(&self.nodes[b].name))
        });
        let mut step = 1;
        while ids.len() > 512 {
            ids = ids
                .chunks(512)
                .enumerate()
                .map(|(i, chunk)| {
                    let start = i * 512 * step;
                    let group = self.group(
                        format!("Items {}–{}", start + 1, start + chunk.len() * step),
                        chunk.to_vec(),
                        mode,
                    );
                    self.nodes[group].view_parent[mode] = id;
                    group
                })
                .collect();
            step *= 512;
        }
        self.nodes[id].children = ids;
    }
    fn finish(mut self) -> Self {
        self.physical = self.nodes.len();
        let mut groups: [Vec<usize>; 6] = Default::default();
        for i in (1..self.physical).rev() {
            if let Some(kind) = self.nodes[i].kind {
                groups[kind].push(i);
                self.files += 1;
            } else {
                self.order(i, 0);
            }
            let p = self.nodes[i].parent;
            self.nodes[p].bytes = self.nodes[p].bytes.saturating_add(self.nodes[i].bytes);
        }
        self.order(0, 0);
        let mut roots = vec![];
        for (kind, ids) in groups.into_iter().enumerate() {
            if ids.is_empty() {
                continue;
            }
            let group = self.group(TYPES[kind].into(), ids, 1);
            self.order(group, 1);
            roots.push(group);
        }
        self.types = self.group("File types".into(), roots, 1);
        self.order(self.types, 1);
        self.nodes[self.types].view_parent[1] = self.types;
        self
    }
    pub fn physical(&self, id: usize) -> bool {
        id < self.physical
    }
    pub fn layout(&self, root: usize, width: f64, height: f64) -> Vec<(usize, Rect)> {
        let mut tiles = vec![];
        self.split(
            &[root],
            self.nodes[root].bytes,
            Rect {
                x: 0.,
                y: 0.,
                w: width,
                h: height,
            },
            &mut tiles,
        );
        tiles
    }
    fn split(&self, ids: &[usize], sum: u64, r: Rect, out: &mut Vec<(usize, Rect)>) {
        if sum == 0 || r.w < 1. || r.h < 1. {
            return;
        }
        if let [id] = ids {
            let e = &self.nodes[*id];
            // Keep a dense group as one selectable tile until zoom gives its
            // children enough pixels. Avoid hiding large files beside empty ones.
            let positive = e.children.partition_point(|&i| self.nodes[i].bytes > 0);
            if e.kind.is_some() || r.w * r.h < (positive as f64 * 6.).max(24.) {
                out.push((*id, r));
            } else {
                self.split(&e.children, sum, r, out);
            }
            return;
        }
        let mut left = self.nodes[ids[0]].bytes;
        let mut n = 1;
        while n + 1 < ids.len() && left < sum / 2 && self.nodes[ids[n]].bytes < sum - 2 * left {
            left += self.nodes[ids[n]].bytes;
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
        self.split(&ids[..n], left, a, out);
        self.split(&ids[n..], sum - left, b, out);
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[test]
fn dense_groups_zoom_without_losing_area() {
    let mut data = Index::default();
    data.push(0, "/".into(), 0, None);
    data.push(0, "photos".into(), 0, None);
    for i in 0..400 {
        data.push(1, format!("{i}.jpg").into(), 4096, Some([0; 3]));
    }
    data.push(0, "movie.mkv".into(), 400 * 4096, Some([0; 3]));
    let data = data.finish();
    let small = data.layout(0, 64., 64.);
    assert_eq!(small.len(), 2);
    assert!(small.iter().any(|(id, r)| *id == 1 && r.w * r.h == 2048.));
    assert_eq!(data.layout(1, 256., 256.).len(), 400);
}
