//! Folder and search results, sorted by the original numbers and timestamps.
use super::Item;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct Row {
    pub file: bool,
    pub path: PathBuf,
    pub index: usize,
}
pub fn rows(items: &[Item], dir: &Path, query: &str, sort: (usize, bool)) -> Vec<Row> {
    let mut folders = HashMap::new();
    let mut result = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let Ok(relative) = item.path.strip_prefix(dir) else {
            continue;
        };
        let Some(first) = relative.iter().next() else {
            continue;
        };
        if query.is_empty() && (item.dir || relative.components().count() > 1) {
            let pos = folders.entry(first).or_insert(index);
            if item.dir && relative == Path::new(first) {
                *pos = index
            }
            continue;
        }
        if !query.is_empty() && !relative.to_string_lossy().to_lowercase().contains(query) {
            continue;
        }
        result.push(Row {
            file: !item.dir,
            path: relative.to_owned(),
            index,
        });
    }
    result.extend(folders.into_iter().map(|(name, index)| Row {
        file: false,
        path: name.into(),
        index,
    }));
    result.sort_unstable_by(|a, b| {
        let (x, y) = (&items[a.index], &items[b.index]);
        let value = match sort.0 {
            1 if a.file && b.file => x.size.cmp(&y.size),
            2 if a.file && b.file => x.packed.cmp(&y.packed),
            3 => (a.file || x.dir)
                .then_some(x.modified)
                .cmp(&(b.file || y.dir).then_some(y.modified)),
            _ => std::cmp::Ordering::Equal,
        }
        .then_with(|| a.path.cmp(&b.path));
        a.file
            .cmp(&b.file)
            .then(if sort.1 { value.reverse() } else { value })
    });
    result
}
