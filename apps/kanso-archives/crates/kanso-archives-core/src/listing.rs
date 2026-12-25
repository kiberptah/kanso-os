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
            let pos = folders.entry(Path::new(first)).or_insert(index);
            if item.dir && relative == Path::new(first) {
                *pos = index
            }
            continue;
        }
        if !query.is_empty() {
            // ZIPs often store just the files. Include each matching parent
            // once, preferring its own metadata if an explicit entry exists.
            let matches = |path: &Path| {
                let name = if query.contains('/') {
                    path.as_os_str()
                } else {
                    path.file_name().unwrap_or_default()
                };
                name.to_string_lossy().to_lowercase().contains(query)
            };
            for parent in relative
                .ancestors()
                .skip(1)
                .filter(|p| !p.as_os_str().is_empty())
            {
                if matches(parent) {
                    folders.entry(parent).or_insert(index);
                }
            }
            if !matches(relative) {
                continue;
            }
            if item.dir {
                folders.insert(relative, index);
                continue;
            }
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
            3 => (a.file || dir.join(&a.path) == x.path)
                .then_some(x.modified)
                .cmp(&(b.file || dir.join(&b.path) == y.path).then_some(y.modified)),
            _ => std::cmp::Ordering::Equal,
        }
        .then_with(|| a.path.cmp(&b.path));
        a.file
            .cmp(&b.file)
            .then(if sort.1 { value.reverse() } else { value })
    });
    result
}

#[test]
fn search_includes_implicit_and_explicit_folders_once() {
    let item = |path: &str, dir| Item {
        path: path.into(),
        dir,
        block: None,
        blocked: false,
        size: None,
        packed: None,
        modified: 0,
        encrypted: false,
        executable: false,
    };
    let items = [
        item("Game/Models/a.png", false),
        item("Game/Models/b.png", false),
        item("Game/Sub/Models", true),
        item("Other/Models", true),
        item("Game/models.txt", false),
    ];
    let found = rows(&items, Path::new("Game"), "models", (0, false));
    assert_eq!(
        found
            .iter()
            .map(|r| (r.path.to_str().unwrap(), r.file))
            .collect::<Vec<_>>(),
        [
            ("Models", false),
            ("Sub/Models", false),
            ("models.txt", true)
        ]
    );
}
