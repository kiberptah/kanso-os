use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StandardCategory {
    Accessories,
    Development,
    Education,
    Games,
    Graphics,
    Internet,
    Multimedia,
    Office,
    Science,
    Settings,
    System,
    Other,
}

impl StandardCategory {
    pub const ALL_ORDERED: &'static [Self] = &[
        Self::Accessories,
        Self::Development,
        Self::Education,
        Self::Games,
        Self::Graphics,
        Self::Internet,
        Self::Multimedia,
        Self::Office,
        Self::Science,
        Self::Settings,
        Self::System,
        Self::Other,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Accessories => "accessories",
            Self::Development => "development",
            Self::Education => "education",
            Self::Games => "games",
            Self::Graphics => "graphics",
            Self::Internet => "internet",
            Self::Multimedia => "multimedia",
            Self::Office => "office",
            Self::Science => "science",
            Self::Settings => "settings",
            Self::System => "system",
            Self::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Accessories => "Accessories",
            Self::Development => "Development",
            Self::Education => "Education",
            Self::Games => "Games",
            Self::Graphics => "Graphics",
            Self::Internet => "Internet",
            Self::Multimedia => "Multimedia",
            Self::Office => "Office",
            Self::Science => "Science",
            Self::Settings => "Settings",
            Self::System => "System",
            Self::Other => "Other",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Accessories => "applications-accessories-symbolic",
            Self::Development => "applications-development-symbolic",
            Self::Education => "applications-science-symbolic",
            Self::Games => "applications-games-symbolic",
            Self::Graphics => "applications-graphics-symbolic",
            Self::Internet => "applications-internet-symbolic",
            Self::Multimedia => "applications-multimedia-symbolic",
            Self::Office => "applications-office-symbolic",
            Self::Science => "applications-science-symbolic",
            Self::Settings => "preferences-system-symbolic",
            Self::System => "applications-system-symbolic",
            Self::Other => "applications-other-symbolic",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let lower = key.trim().to_ascii_lowercase();
        Self::ALL_ORDERED
            .iter()
            .copied()
            .find(|c| c.key() == lower || c.label().eq_ignore_ascii_case(&lower))
    }
}

/// Extensible category identifier supporting built-in `All`, standard XDG categories,
/// and user-defined custom categories (`CategoryId::Custom`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum CategoryId {
    All,
    Standard(StandardCategory),
    Custom(String),
}

impl CategoryId {
    pub fn key(&self) -> String {
        match self {
            Self::All => "all".to_string(),
            Self::Standard(std_cat) => std_cat.key().to_string(),
            Self::Custom(id) => format!("custom:{id}"),
        }
    }

    pub fn from_key(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("all") {
            return Self::All;
        }
        if let Some(custom_id) = trimmed.strip_prefix("custom:") {
            if !custom_id.is_empty() {
                return Self::Custom(custom_id.to_string());
            }
        }
        if let Some(std_cat) = StandardCategory::from_key(trimmed) {
            return Self::Standard(std_cat);
        }
        Self::Custom(trimmed.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryDescriptor {
    pub id: CategoryId,
    pub label: String,
    pub icon_name: String,
    pub count: usize,
}

/// Maps raw freedesktop `Categories=` tags into normalized top-level Kanso categories.
/// Always returns at least one category (`StandardCategory::Other` as fallback).
pub fn map_xdg_categories(raw_tags: &[String]) -> Vec<StandardCategory> {
    let mut matched = Vec::new();
    let mut add = |cat: StandardCategory| {
        if !matched.contains(&cat) {
            matched.push(cat);
        }
    };

    for tag in raw_tags {
        match tag.trim() {
            "AudioVideo" | "Audio" | "Video" | "Player" | "Recorder" | "Music" | "Mixer" => {
                add(StandardCategory::Multimedia);
            }
            "Development" | "IDE" | "RevisionControl" | "Debugger" | "WebDevelopment" => {
                add(StandardCategory::Development);
            }
            "Education" => add(StandardCategory::Education),
            "Game" | "Emulator" => add(StandardCategory::Games),
            "Graphics" | "2DGraphics" | "3DGraphics" | "VectorGraphics" | "RasterGraphics"
            | "Photography" | "Viewer" => {
                add(StandardCategory::Graphics);
            }
            "Network" | "WebBrowser" | "Email" | "InstantMessaging" | "Chat" | "FileTransfer"
            | "RemoteAccess" => {
                add(StandardCategory::Internet);
            }
            "Office" | "WordProcessor" | "Spreadsheet" | "Presentation" | "Calendar"
            | "Finance" => {
                add(StandardCategory::Office);
            }
            "Science" | "Math" | "Physics" | "Chemistry" | "Engineering" => {
                add(StandardCategory::Science);
            }
            "Settings" | "DesktopSettings" | "HardwareSettings" => {
                add(StandardCategory::Settings);
            }
            "System" | "TerminalEmulator" | "FileManager" | "Monitor" | "PackageManager"
            | "Filesystem" => {
                add(StandardCategory::System);
            }
            "Utility" | "TextEditor" | "Calculator" | "Archiving" | "Compression" | "Clock"
            | "Accessibility" => {
                add(StandardCategory::Accessories);
            }
            _ => {}
        }
    }

    if matched.is_empty() {
        matched.push(StandardCategory::Other);
    } else {
        matched.sort();
    }

    matched
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_freedesktop_categories_and_falls_back_to_other() {
        let tags: Vec<String> = ["Network", "WebBrowser", "GTK"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(map_xdg_categories(&tags), vec![StandardCategory::Internet]);

        let unknown: Vec<String> = ["GTK", "X-CustomTag"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(map_xdg_categories(&unknown), vec![StandardCategory::Other]);
    }

    #[test]
    fn parses_category_keys_roundtrip() {
        assert_eq!(CategoryId::from_key("all"), CategoryId::All);
        assert_eq!(
            CategoryId::from_key("internet"),
            CategoryId::Standard(StandardCategory::Internet)
        );
        assert_eq!(
            CategoryId::from_key("custom:work"),
            CategoryId::Custom("work".to_string())
        );
    }
}
