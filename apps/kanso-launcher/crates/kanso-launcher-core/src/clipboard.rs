//! Session-only history. Never serialize clip contents or include them in diagnostics.
use std::time::Instant;

pub const MAX_BYTES: usize = 8 * 1024 * 1024;
const BUDGET: usize = 32 * 1024 * 1024;
const LIMIT: usize = 100;

pub fn preferred_type(types: &[String]) -> Option<&str> {
    if types.iter().any(|t| {
        matches!(
            t.to_ascii_lowercase().as_str(),
            "application/x-password"
                | "application/x-password-manager"
                | "x-kde-passwordmanagerhint"
                | "x-kde-passwordmanagerhint-secret"
                | "application/x-keepassxc"
                | "application/x-sensitive"
        )
    }) {
        return None;
    }
    [
        "image/png",
        "text/plain;charset=utf-8",
        "utf8_string",
        "text/plain",
    ]
    .into_iter()
    .find_map(|want| {
        types
            .iter()
            .find(|s| s.eq_ignore_ascii_case(want))
            .map(String::as_str)
    })
}

#[derive(PartialEq)]
pub enum Content {
    Text(String),
    Png(Vec<u8>),
}

impl Content {
    pub fn parse(bytes: Vec<u8>, image: bool) -> Option<Self> {
        if bytes.is_empty() || bytes.len() > MAX_BYTES {
            return None;
        }
        if image {
            if !bytes.starts_with(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR") || bytes.len() < 24 {
                return None;
            }
            let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
            let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
            if !(1..=16_777_216).contains(&width.checked_mul(height)?) {
                return None;
            }
            Some(Self::Png(bytes))
        } else {
            let s = String::from_utf8(bytes).ok()?;
            (!s.contains('\0') && !s.trim().is_empty() && s.len() <= 1024 * 1024)
                .then_some(Self::Text(s))
        }
    }
    fn size(&self) -> usize {
        match self {
            Self::Text(s) => s.len(),
            Self::Png(b) => b.len(),
        }
    }
    pub fn label(&self) -> &str {
        match self {
            Self::Text(s) => s,
            Self::Png(_) => "Image · PNG",
        }
    }
}
pub struct Clip {
    pub id: u64,
    pub content: Content,
    pub pinned: bool,
    pub time: Instant,
    search: String,
}
#[derive(Default)]
pub struct History {
    entries: Vec<Clip>,
    sequence: u64,
}
impl History {
    pub fn add(&mut self, content: Content) -> Option<u64> {
        if self.entries.first().is_some_and(|c| c.content == content) {
            return None;
        }
        // Do not evict usable history if pins leave too little room even after eviction.
        if self
            .entries
            .iter()
            .filter(|c| c.pinned)
            .map(|c| c.content.size())
            .sum::<usize>()
            + content.size()
            > BUDGET
        {
            return None;
        }
        let mut size =
            self.entries.iter().map(|c| c.content.size()).sum::<usize>() + content.size();
        while self.entries.len() >= LIMIT || size > BUDGET {
            let i = self.entries.iter().rposition(|c| !c.pinned)?;
            size -= self.entries.remove(i).content.size();
        }
        self.sequence += 1;
        self.entries.insert(
            0,
            Clip {
                id: self.sequence,
                search: content.label().to_lowercase(),
                content,
                pinned: false,
                time: Instant::now(),
            },
        );
        Some(self.sequence)
    }
    pub fn matches(&self, query: &str) -> Vec<&Clip> {
        let q = query.trim().to_lowercase();
        let mut rows: Vec<_> = self
            .entries
            .iter()
            .filter(|c| c.search.contains(&q))
            .collect();
        rows.sort_by_key(|c| !c.pinned);
        rows
    }
    pub fn get(&self, id: u64) -> Option<&Clip> {
        self.entries.iter().find(|c| c.id == id)
    }
    pub fn pin(&mut self, id: u64) {
        if let Some(c) = self.entries.iter_mut().find(|c| c.id == id) {
            c.pinned = !c.pinned
        }
    }
    pub fn remove(&mut self, id: u64) {
        self.entries.retain(|c| c.id != id)
    }
    pub fn clear_recent(&mut self) {
        self.entries.retain(|c| c.pinned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_secrets_and_invalid_payloads() {
        let mut types = vec!["text/plain".into(), "image/png".into()];
        assert_eq!(preferred_type(&types), Some("image/png"));
        types.push("x-kde-passwordManagerHint".into());
        assert_eq!(preferred_type(&types), None);
        assert!(Content::parse(vec![255], false).is_none());
        assert!(Content::parse(vec![0], true).is_none());
        assert!(Content::parse(vec![0; MAX_BYTES + 1], false).is_none());
    }
    #[test]
    fn pinned_survive_eviction_filter_and_clear() {
        let mut h = History::default();
        for i in 0..110 {
            for _ in 0..2 {
                h.add(Content::Text(format!("Sample {i}")));
            }
            if i == 0 {
                h.pin(1)
            }
        }
        let rows = h.matches("SAMPLE");
        assert_eq!(rows.len(), 100);
        assert_eq!(rows[0].id, 1);
        assert_eq!(rows[1].id, 110);
        h.clear_recent();
        assert_eq!(h.matches("").len(), 1);
        h.remove(1);
        assert!(h.matches("").is_empty());
    }
}
