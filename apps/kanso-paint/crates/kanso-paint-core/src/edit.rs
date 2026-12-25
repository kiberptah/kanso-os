use super::*;
use std::collections::{HashMap, HashSet};

/// Content revisions are independent of the cursor. A new branch can have
/// the same length as a saved branch without representing the saved file.
#[derive(Clone)]
pub struct Step {
    pub name: String,
    pub state: State,
    pub revision: u64,
}
pub struct History {
    pub entries: Vec<Step>,
    pub cursor: usize,
    next: u64,
    saved: Option<u64>,
}
impl History {
    pub fn new(state: State, name: &str) -> Self {
        Self {
            entries: vec![Step {
                name: name.into(),
                state,
                revision: 0,
            }],
            cursor: 0,
            next: 1,
            saved: Some(0),
        }
    }
    pub fn current(&self) -> &Step {
        &self.entries[self.cursor]
    }
    pub fn dirty(&self) -> bool {
        self.saved != Some(self.current().revision)
    }
    pub fn mark_saved(&mut self) {
        self.saved = Some(self.current().revision);
    }
    pub fn mark_unsaved(&mut self) {
        self.saved = None
    }
    pub fn jump(&mut self, index: usize) -> Option<State> {
        let state = self.entries.get(index)?.state.clone();
        self.cursor = index;
        Some(state)
    }
    pub fn record(&mut self, s: &State, name: &str) {
        let edited = self.current().state.doc != s.doc;
        if !edited && self.current().state.selection == s.selection {
            return;
        }
        self.entries.truncate(self.cursor + 1);
        let revision = if edited {
            self.next += 1;
            self.next - 1
        } else {
            self.current().revision
        };
        self.entries.push(Step {
            name: name.into(),
            state: s.clone(),
            revision,
        });
        // Keep the last edit reversible even for large imported images.
        let mut buffers = HashSet::new();
        let mut masks = HashSet::new();
        let mut bytes = 0usize;
        let mut keep = 0;
        for (i, step) in self.entries.iter().enumerate().rev() {
            if let Some(sel) = &step.state.selection {
                let (p, size) = sel.storage();
                if masks.insert(p) {
                    bytes += size
                }
            }
            for layer in &step.state.doc.layers {
                for object in &layer.objects {
                    if let Content::Pixels(p) = &object.kind {
                        if buffers.insert(Arc::as_ptr(p)) {
                            bytes += p.as_raw().len()
                        }
                    }
                }
            }
            if (bytes > 384 * 1024 * 1024 || self.entries.len() - i > 128)
                && self.entries.len() - i > 2
            {
                keep = i + 1;
                break;
            }
        }
        self.entries.drain(..keep);
        self.cursor = self.entries.len() - 1;
    }
}
impl Object {
    pub fn scale(&mut self, x: f64, y: f64) {
        self.x *= x;
        self.y *= y;
        self.w *= x;
        self.h *= y;
        match &mut self.kind {
            Content::Text { size, .. } => *size = (*size * y).clamp(0.01, 16384.),
            Content::Shape { width, radius, .. } => {
                *width *= x.min(y);
                *radius *= x.min(y)
            }
            _ => {}
        }
    }
}

impl Layer {
    fn free_groups(&self) -> impl Iterator<Item = u32> {
        let occupied: HashSet<_> = self.objects.iter().filter_map(|o| o.group).collect();
        (1..=u32::MAX).filter(move |id| !occupied.contains(id))
    }
    // A source group may already exist here, particularly after Ctrl-drag.
    // Give each incoming group one fresh ID independent of insertion order.
    fn remap_groups(&self, objects: &mut [Object]) {
        let mut ids = self.free_groups();
        let mut map = HashMap::new();
        for o in objects.iter_mut() {
            if let Some(old) = o.group {
                o.group = *map.entry(old).or_insert_with(|| ids.next());
            }
        }
        prune_groups(objects)
    }
}

fn prune_groups(objects: &mut [Object]) {
    let mut seen = HashSet::new();
    let mut multiple = HashSet::new();
    for group in objects.iter().filter_map(|o| o.group) {
        if !seen.insert(group) {
            multiple.insert(group);
        }
    }
    for o in objects {
        o.group = o.group.filter(|id| multiple.contains(id))
    }
}

impl State {
    pub fn group(&mut self, ungroup: bool) {
        if !self.target_unlocked() || self.selected.is_empty() {
            return;
        }
        let groups: HashSet<_> = self
            .selected
            .iter()
            .filter_map(|&i| self.layer().objects[i].group)
            .collect();
        if ungroup {
            let included = |o: &Object| o.group.is_some_and(|id| groups.contains(&id));
            if self.layer().objects.iter().any(|o| o.locked && included(o)) {
                return;
            }
            for o in self.layer_mut().objects.iter_mut().filter(|o| included(o)) {
                o.group = None
            }
        } else if self.selected.len() > 1 {
            let id = self.layer().free_groups().next();
            for &i in &self.selected {
                self.doc.layers[self.layer].objects[i].group = id;
            }
            prune_groups(&mut self.layer_mut().objects)
        }
    }
    /// The sidebar can still target a single member. Direct manipulation
    /// expands only the visible unlocked peers of the touched object.
    pub fn canvas_select(&mut self, i: usize, toggle: bool) -> bool {
        let objects = &self.doc.layers[self.layer].objects;
        let group = objects[i].group;
        let member = |j: usize| {
            j == i
                || (group.is_some()
                    && objects[j].group == group
                    && objects[j].visible
                    && !objects[j].locked)
        };
        if toggle && self.selected.contains(&i) {
            self.selected.retain(|&j| !member(j));
            return false;
        }
        if !toggle && !self.selected.contains(&i) {
            self.selected.clear()
        }
        self.selected.retain(|&j| !member(j));
        self.selected
            .extend((0..objects.len()).filter(|&j| j != i && member(j)));
        self.selected.push(i);
        true
    }
    pub fn expand_groups(&mut self) {
        let objects = &self.doc.layers[self.layer].objects;
        let groups: HashSet<_> = self
            .selected
            .iter()
            .filter_map(|&i| objects[i].group)
            .collect();
        let active: HashSet<_> = self.selected.iter().copied().collect();
        for (i, o) in objects.iter().enumerate() {
            if !active.contains(&i)
                && o.visible
                && !o.locked
                && o.group.is_some_and(|id| groups.contains(&id))
            {
                self.selected.push(i)
            }
        }
    }

    pub fn select_layer(&mut self, i: usize) {
        self.layer = i;
        self.selected.clear()
    }
    pub fn push_layer(&mut self, layer: Layer) {
        let i = self.layer + 1;
        self.doc.layers.insert(i, layer);
        self.select_layer(i);
    }
    pub fn push_object(&mut self, o: Object) {
        let i = self.layer().objects.len();
        self.layer_mut().objects.push(o);
        self.selected = vec![i];
    }
    pub fn target_unlocked(&self) -> bool {
        self.editable()
            && self
                .selected
                .iter()
                .all(|i| !self.layer().objects[*i].locked)
    }
    pub fn remove_selected(&mut self) {
        if !self.target_unlocked() {
            return;
        }
        self.detach_selected();
        prune_groups(&mut self.layer_mut().objects);
    }
    fn detach_selected(&mut self) {
        self.selected.sort_unstable();
        self.selected.dedup();
        while let Some(i) = self.selected.pop() {
            self.layer_mut().objects.remove(i);
        }
    }
    pub fn insert_objects(&mut self, mut objects: Vec<Object>) {
        self.layer().remap_groups(&mut objects);
        let start = self.layer().objects.len();
        self.selected = (start..start + objects.len()).collect();
        self.layer_mut().objects.extend(objects);
    }

    pub fn duplicate(&mut self) {
        if self.selected.is_empty() {
            let mut layer = self.layer().clone();
            layer.name.push_str(" copy");
            self.push_layer(layer);
        } else if self.target_unlocked() {
            let mut copies = self.selection_objects();
            for obj in &mut copies {
                obj.x += 10.;
                obj.y += 10.;
                obj.name.push_str(" copy")
            }
            self.insert_objects(copies);
        }
    }
    pub fn selection_objects(&self) -> Vec<Object> {
        self.layer()
            .objects
            .iter()
            .enumerate()
            .filter(|(i, _)| self.selected.contains(i))
            .map(|(_, o)| o.clone())
            .collect()
    }
    /// Layer rows are displayed in reverse paint order. The row's upper
    /// half inserts above the target, accounting for removal of the source.
    pub fn drop_layer(&mut self, from: usize, to: usize, above: bool) {
        let layers = &mut self.doc.layers;
        if from >= layers.len() || to >= layers.len() || layers[from].locked {
            return;
        }
        let at = to + usize::from(above);
        let dest = at - usize::from(from < at);
        if dest != from {
            let layer = layers.remove(from);
            layers.insert(dest, layer);
            self.select_layer(dest);
        }
    }

    pub fn merge_down(&mut self) -> Result<(), String> {
        let i = self.layer;
        if i == 0 {
            return Err("Choose a layer above the bottom layer.".into());
        }
        let pair = &self.doc.layers[i - 1..=i];
        if pair
            .iter()
            .any(|l| l.locked || !l.visible || l.objects.iter().any(|o| o.locked))
        {
            return Err(
                "Show both layers and unlock them and their objects before merging.".into(),
            );
        }
        let mut doc = Document::new(self.doc.width, self.doc.height);
        doc.layers = pair.to_vec();
        let mut merged = Layer::new(&pair[0].name);
        merged
            .objects
            .push(Object::pixels(try_render(&doc).map_err(|e| e.to_string())?));
        // A non-normal blend may depend on the remaining stack. Only merge
        // if we can reproduce the same pixels before upper layers and filters.
        if i > 1 && pair.iter().any(|l| l.blend != Blend::Normal) {
            doc.layers = self.doc.layers[..=i].to_vec();
            let before = try_render(&doc).map_err(|e| e.to_string())?;
            doc.layers.truncate(i - 1);
            doc.layers.push(merged);
            let mut matched = false;
            for mode in [pair[0].blend, pair[1].blend, Blend::Normal] {
                doc.layers[i - 1].blend = mode;
                if try_render(&doc).map_err(|e| e.to_string())? == before {
                    matched = true;
                    break;
                }
            }
            if !matched {
                return Err("Merging these blend modes would change the image. Export a flattened copy to preserve its appearance.".into());
            }
            merged = doc.layers.pop().unwrap();
        }
        self.doc.layers.splice(i - 1..=i, [merged]);
        self.select_layer(i - 1);
        Ok(())
    }

    pub fn move_objects(&mut self, to: usize, at: usize) {
        if self.selected.is_empty() || !self.target_unlocked() || self.doc.layers[to].locked {
            return;
        }
        let mut at = at.min(self.doc.layers[to].objects.len());
        if to == self.layer {
            at -= self.selected.iter().filter(|i| **i < at).count()
        }
        let mut items = self.selection_objects();
        self.detach_selected();
        if to != self.layer {
            prune_groups(&mut self.layer_mut().objects);
            self.doc.layers[to].remap_groups(&mut items)
        }
        self.select_layer(to);
        self.selected = (at..at + items.len()).collect();
        self.layer_mut().objects.splice(at..at, items);
    }
    pub fn resize(&mut self, width: u32, height: u32, scale: bool) {
        if scale {
            let x = width as f64 / self.doc.width as f64;
            let y = height as f64 / self.doc.height as f64;
            for obj in self.doc.layers.iter_mut().flat_map(|l| &mut l.objects) {
                obj.scale(x, y);
            }
        }
        self.doc.width = width;
        self.doc.height = height;
        self.selection = None;
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extreme_resizes_keep_text_saveable() {
        let mut s = State::new(Document::new(1, 4000));
        s.push_object(Object::new(
            "Label",
            Content::Text {
                text: "Label".into(),
                font: "Sans".into(),
                size: 32.,
                bold: false,
                italic: false,
                align: 0,
                wrap: None,
            },
            0.,
            0.,
            1.,
            40.,
        ));
        s.resize(1, 1, true);
        files::validate_project(&s.doc).unwrap();
        if let Content::Text { size, .. } = &mut s.object_mut().unwrap().kind {
            assert_eq!(*size, 0.01);
            *size = 32.;
        }
        s.resize(1, 4000, true);
        files::validate_project(&s.doc).unwrap();
        assert!(matches!(
            s.object().unwrap().kind,
            Content::Text { size: 16384., .. }
        ));
    }

    #[test]
    fn layer_drop_accounts_for_both_sides_and_source_direction() {
        let mut s = State::new(Document::new(1, 1));
        s.doc.layers = ["a", "b", "c", "d"].map(Layer::new).to_vec();
        let order = |s: &State| {
            s.doc
                .layers
                .iter()
                .map(|l| l.name.as_str())
                .collect::<String>()
        };
        s.drop_layer(0, 2, false);
        assert_eq!(order(&s), "bacd");
        s.drop_layer(3, 1, true);
        assert_eq!(order(&s), "badc");
        s.drop_layer(2, 3, true);
        assert_eq!(order(&s), "bacd");
        s.drop_layer(3, 0, false);
        assert_eq!(order(&s), "dbac");
        s.layer_mut().locked = true;
        s.drop_layer(0, 3, true);
        assert_eq!(order(&s), "dbac");
    }

    #[test]
    fn merge_preserves_deeper_blends_or_leaves_original_untouched() {
        let bitmap = |color| Object::pixels(RgbaImage::from_pixel(1, 1, image::Rgba(color)));
        let mut s = State::new(Document::new(1, 1));
        s.push_object(bitmap([220, 30, 100, 255]));
        s.push_layer(Layer::new("Shading"));
        s.layer_mut().blend = Blend::Multiply;
        s.push_object(bitmap([128, 128, 128, 255]));
        s.push_layer(Layer::new("Empty"));
        let before = render(&s.doc);
        s.merge_down().unwrap();
        assert_eq!(s.layer().blend, Blend::Multiply);
        assert_eq!(render(&s.doc), before);
        s.push_layer(Layer::new("Highlight"));
        s.push_object(bitmap([0, 255, 255, 128]));
        let before = s.clone();
        assert!(s.merge_down().is_err());
        assert_eq!(s, before);
    }

    #[test]
    fn save_jump_branch() {
        let mut s = State::new(Document::new(4, 5));
        let mut h = History::new(s.clone(), "Create");
        s.push_layer(Layer::new("label"));
        h.record(&s, "New layer");
        h.mark_saved();
        s.selection = Some(tools::Selection::all(4, 5));
        h.record(&s, "Select");
        assert!(!h.dirty());
        s = h.jump(0).unwrap();
        assert!(h.dirty());
        s.push_layer(Layer::new("different"));
        h.record(&s, "Other layer");
        assert!(h.dirty());
        assert!(h.jump(2).is_none());
    }
    #[test]
    fn object_order_and_lock() {
        let mut s = State::new(Document::new(5, 5));
        for i in 0..4 {
            let mut o = Object::pixels(RgbaImage::new(1, 1));
            o.name = i.to_string();
            s.push_object(o)
        }
        s.push_layer(Layer::new("above"));
        s.select_layer(0);
        s.selected = vec![2, 0];
        s.move_objects(1, 0);
        assert_eq!(s.layer().objects[0].name, "0");
        assert_eq!(s.layer().objects[1].name, "2");
        s.layer_mut().locked = true;
        s.remove_selected();
        assert_eq!(s.layer().objects.len(), 2);
    }

    #[test]
    fn group_roundtrip_selection_and_history() {
        let mut s = State::new(Document::new(8, 8));
        for _ in 0..3 {
            s.push_object(Object::pixels(RgbaImage::new(1, 1)))
        }
        s.selected = vec![0, 2];
        let mut h = History::new(s.clone(), "New");
        s.group(false);
        h.record(&s, "Group");
        assert_eq!(h.jump(0).unwrap().layer().objects[0].group, None);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("group.kpaint");
        files::save(&s.doc, &path, files::WriteMode::New).unwrap();
        s = State::new(files::load(&path).unwrap());
        assert!(s.canvas_select(0, false));
        assert_eq!(s.selected, [2, 0]);
        assert!(s.canvas_select(1, true));
        assert!(!s.canvas_select(2, true));
        assert_eq!(s.selected, [1]);
        s.selected = vec![2];
        s.group(true);
        assert!(s.layer().objects.iter().all(|o| o.group.is_none()));
    }

    #[test]
    fn duplicated_and_moved_groups_are_independent() {
        let mut s = State::new(Document::new(20, 20));
        for _ in 0..2 {
            s.push_object(Object::pixels(RgbaImage::new(1, 1)))
        }
        s.selected = vec![0, 1];
        s.group(false);
        s.duplicate();
        assert_ne!(s.layer().objects[0].group, s.layer().objects[2].group);
        s.selected.clear();
        s.canvas_select(2, false);
        assert_eq!(s.selected, [3, 2]);
        s.push_layer(s.layer().clone());
        s.select_layer(0);
        s.canvas_select(0, false);
        s.move_objects(1, 0);
        s.selected.clear();
        s.canvas_select(0, false);
        assert_eq!(s.selected, [1, 0]);
        s.selected = vec![1];
        s.move_objects(1, usize::MAX);
        assert_eq!(
            s.layer().objects[0].group,
            s.layer().objects.last().unwrap().group
        );
        s.move_objects(0, 0);
        assert!(s.layer().objects[0].group.is_none());
        assert!(s.doc.layers[1].objects[0].group.is_none());
    }
}
