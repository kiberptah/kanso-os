use crate::category::{CategoryDescriptor, CategoryId, StandardCategory};
use crate::config::{AppGroupingMode, LauncherConfig};
use crate::desktop::{discover_desktop_apps, DesktopApp};
use crate::model::{ItemKind, LaunchAction, LauncherItem, LauncherSection};
use crate::search::search_items;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

pub const RECENTLY_ADDED_LIMIT: usize = 3;

/// Pluggable item provider abstraction.
/// MVP uses `DesktopAppProvider`; future search, math calculator, clipboard history,
/// and system power controls plug in via this trait without rewriting the UI shell.
pub trait ItemProvider {
    fn id(&self) -> &'static str;
    fn items(&self) -> Vec<LauncherItem>;
}

#[derive(Debug, Clone)]
pub struct LauncherIndex {
    pub apps: Vec<DesktopApp>,
    pub items: Vec<LauncherItem>,
    pub categories: Vec<CategoryDescriptor>,
}

impl LauncherIndex {
    pub fn build(app_dirs: &[PathBuf], cfg: &LauncherConfig) -> Self {
        let apps = discover_desktop_apps(app_dirs);
        Self::from_apps(apps, cfg)
    }

    pub fn from_apps(apps: Vec<DesktopApp>, cfg: &LauncherConfig) -> Self {
        let mut items = Vec::with_capacity(apps.len());

        for app in &apps {
            let Some(argv) = app.resolve_launch_argv() else {
                continue;
            };
            let mut cats: Vec<CategoryId> = app
                .categories
                .iter()
                .copied()
                .map(CategoryId::Standard)
                .collect();

            for custom in &cfg.custom_categories {
                if custom
                    .desktop_ids
                    .iter()
                    .any(|id| id.eq_ignore_ascii_case(&app.desktop_id))
                {
                    cats.push(CategoryId::Custom(custom.id.clone()));
                }
            }

            let details = crate::entries::Details::from_app(app);
            items.push(LauncherItem {
                id: app.desktop_id.clone(),
                kind: ItemKind::Application,
                title: details.name,
                subtitle: (!details.description.is_empty()).then_some(details.description),
                icon: (!details.icon.is_empty()).then_some(details.icon),
                categories: cats,
                keywords: app.keywords.clone(),
                desktop_path: Some(app.desktop_path.clone()),
                appimage_id: app.appimage_id.clone(),
                flatpak_id: app.flatpak_id.clone(),
                added_epoch_secs: app.added_epoch_secs,
                modified_epoch_secs: app.modified_epoch_secs,
                action: LaunchAction::ExecCommand {
                    display: crate::display::DisplayMode::for_command(
                        &argv,
                        app.terminal,
                        app.flatpak_id.is_some(),
                        cfg.xwayland_apps.contains(&app.desktop_id),
                    ),
                    argv,
                    working_dir: app.working_dir.clone(),
                },
            });
        }

        items.extend(
            cfg.shortcuts
                .iter()
                .filter_map(|(id, shortcut)| shortcut.item(id, cfg.xwayland_apps.contains(id))),
        );
        for item in &mut items {
            if let Some(changes) = cfg.app_overrides.get(&item.id) {
                changes.apply(item);
            }
        }
        if !cfg.app_overrides.is_empty() || !cfg.shortcuts.is_empty() {
            items.sort_by_cached_key(|item| {
                (
                    item.title.to_lowercase(),
                    item.title.clone(),
                    item.id.clone(),
                )
            });
        }

        let mut categories = Vec::new();
        categories.push(CategoryDescriptor {
            id: CategoryId::All,
            label: "All".to_string(),
            icon_name: "view-app-grid-symbolic".to_string(),
            count: items.len(),
        });

        // User-defined custom categories (when configured) appear right under "All"
        let mut seen_custom = HashSet::new();
        for custom in &cfg.custom_categories {
            if custom.id.trim().is_empty() || !seen_custom.insert(custom.id.clone()) {
                continue;
            }
            let cat_id = CategoryId::Custom(custom.id.clone());
            let count = items
                .iter()
                .filter(|item| item.categories.contains(&cat_id))
                .count();
            if count > 0 {
                categories.push(CategoryDescriptor {
                    id: cat_id,
                    label: custom.label.clone(),
                    icon_name: custom.icon.clone(),
                    count,
                });
            }
        }

        for &std_cat in StandardCategory::ALL_ORDERED {
            let cat_id = CategoryId::Standard(std_cat);
            let count = items
                .iter()
                .filter(|item| item.categories.contains(&cat_id))
                .count();
            if count > 0 {
                categories.push(CategoryDescriptor {
                    id: cat_id,
                    label: std_cat.label().to_string(),
                    icon_name: std_cat.icon_name().to_string(),
                    count,
                });
            }
        }

        Self {
            apps,
            items,
            categories,
        }
    }

    pub fn items_for_category<'a>(&'a self, category: &CategoryId) -> Vec<&'a LauncherItem> {
        match category {
            CategoryId::All => self.items.iter().collect(),
            target => self
                .items
                .iter()
                .filter(|item| item.categories.contains(target))
                .collect(),
        }
    }

    /// Searches across all indexed launcher applications.
    pub fn search(&self, query: &str) -> Vec<LauncherItem> {
        search_items(&self.items, query)
    }

    /// Returns the most recently added applications (newest first, up to `limit`).
    pub fn recently_added_items(&self, limit: usize) -> Vec<LauncherItem> {
        if limit == 0 || self.items.is_empty() {
            return Vec::new();
        }
        let mut sorted = self.items.clone();
        sorted.sort_by(|a, b| {
            b.added_epoch_secs
                .cmp(&a.added_epoch_secs)
                .then_with(|| b.modified_epoch_secs.cmp(&a.modified_epoch_secs))
                .then_with(|| {
                    a.title
                        .to_ascii_lowercase()
                        .cmp(&b.title.to_ascii_lowercase())
                })
                .then_with(|| a.id.cmp(&b.id))
        });
        sorted.truncate(limit);
        sorted
    }

    /// Finds an indexed application by desktop ID (case-insensitive).
    pub fn find_item_by_id(&self, desktop_id: &str) -> Option<&LauncherItem> {
        self.items
            .iter()
            .find(|item| item.id.eq_ignore_ascii_case(desktop_id))
    }

    /// Builds the structured sections for the `All` A–Z view:
    /// 1. "Recently added" (last `RECENTLY_ADDED_LIMIT` apps) on top
    /// 2. Alphabetical sections (`#`, `A`..`Z`, plus any non-ASCII initials)
    pub fn all_apps_sections(&self) -> Vec<LauncherSection> {
        if self.items.is_empty() {
            return Vec::new();
        }

        let mut sections = Vec::new();
        let recent = self.recently_added_items(RECENTLY_ADDED_LIMIT);
        if !recent.is_empty() {
            sections.push(LauncherSection {
                title: "Recently added".to_string(),
                icon_name: None,
                items: recent,
            });
        }

        // Order `#` first, then ASCII `A`..`Z`, then any non-ASCII letters alphabetically.
        let mut grouped: BTreeMap<(u8, String), Vec<LauncherItem>> = BTreeMap::new();
        for item in &self.items {
            let key = alpha_section_key(&item.title);
            let bucket = if key == "#" {
                0
            } else if key.len() == 1 && key.as_bytes()[0].is_ascii_uppercase() {
                1
            } else {
                2
            };
            grouped.entry((bucket, key)).or_default().push(item.clone());
        }

        for ((_, title), items) in grouped {
            sections.push(LauncherSection {
                title,
                icon_name: None,
                items,
            });
        }

        sections
    }

    /// Builds expanded (non-collapsed) category sections for every populated category,
    /// preserving each category's label and symbolic icon.
    pub fn categorized_apps_sections(&self) -> Vec<LauncherSection> {
        let mut sections = Vec::new();
        for cat in &self.categories {
            if matches!(cat.id, CategoryId::All) {
                continue;
            }
            let items: Vec<LauncherItem> = self
                .items_for_category(&cat.id)
                .into_iter()
                .cloned()
                .collect();
            if !items.is_empty() {
                sections.push(LauncherSection {
                    title: cat.label.clone(),
                    icon_name: Some(cat.icon_name.clone()),
                    items,
                });
            }
        }
        sections
    }

    /// Returns the All Apps sections for the requested grouping mode.
    pub fn sections_for_grouping(&self, mode: AppGroupingMode) -> Vec<LauncherSection> {
        match mode {
            AppGroupingMode::Alphabetical => self.all_apps_sections(),
            AppGroupingMode::Categories => self.categorized_apps_sections(),
        }
    }

    pub fn resolve_default_category(
        &self,
        requested: Option<&str>,
        cfg: &LauncherConfig,
    ) -> CategoryId {
        let candidate = requested
            .filter(|s| !s.trim().is_empty())
            .map(CategoryId::from_key)
            .unwrap_or_else(|| CategoryId::from_key(&cfg.default_category));

        if self.categories.iter().any(|c| c.id == candidate) {
            candidate
        } else {
            CategoryId::All
        }
    }
}

pub fn alpha_section_key(title: &str) -> String {
    let Some(ch) = title.trim_start().chars().next() else {
        return "#".to_string();
    };
    if ch.is_ascii_alphabetic() {
        ch.to_ascii_uppercase().to_string()
    } else if ch.is_alphabetic() {
        ch.to_uppercase().to_string()
    } else {
        "#".to_string()
    }
}

pub struct DesktopAppProvider {
    index: LauncherIndex,
}

impl DesktopAppProvider {
    pub fn new(app_dirs: &[PathBuf], cfg: &LauncherConfig) -> Self {
        Self {
            index: LauncherIndex::build(app_dirs, cfg),
        }
    }

    pub fn index(&self) -> &LauncherIndex {
        &self.index
    }
}

impl ItemProvider for DesktopAppProvider {
    fn id(&self) -> &'static str {
        "desktop-applications"
    }

    fn items(&self) -> Vec<LauncherItem> {
        self.index.items.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CustomCategoryConfig;

    fn sample_app(id: &str, name: &str, cats: Vec<StandardCategory>) -> DesktopApp {
        sample_app_with_times(id, name, cats, 1000, 1000)
    }

    fn sample_app_with_times(
        id: &str,
        name: &str,
        cats: Vec<StandardCategory>,
        added: u64,
        modified: u64,
    ) -> DesktopApp {
        DesktopApp {
            desktop_id: id.to_string(),
            name: name.to_string(),
            generic_name: None,
            comment: Some(format!("{name} description")),
            icon: Some("application-x-executable".to_string()),
            exec: format!("/usr/bin/{name}"),
            working_dir: None,
            terminal: false,
            categories: cats,
            raw_categories: Vec::new(),
            keywords: Vec::new(),
            desktop_path: PathBuf::from(format!("/usr/share/applications/{id}")),
            appimage_id: None,
            flatpak_id: None,
            added_epoch_secs: added,
            modified_epoch_secs: modified,
        }
    }

    #[test]
    fn builds_recently_added_top_3_and_a_to_z_sections_for_all_view() {
        let cfg = LauncherConfig::default();
        let index = LauncherIndex::from_apps(
            vec![
                sample_app_with_times(
                    "7zip.desktop",
                    "7-Zip",
                    vec![StandardCategory::Accessories],
                    100,
                    100,
                ),
                sample_app_with_times(
                    "btop.desktop",
                    "btop++",
                    vec![StandardCategory::System],
                    200,
                    200,
                ),
                sample_app_with_times(
                    "btrfs.desktop",
                    "Btrfs Assistant",
                    vec![StandardCategory::System],
                    500,
                    100,
                ),
                sample_app_with_times(
                    "firefox.desktop",
                    "Firefox",
                    vec![StandardCategory::Internet],
                    500,
                    400,
                ),
                sample_app_with_times(
                    "zeta.desktop",
                    "Zeta",
                    vec![StandardCategory::Other],
                    900,
                    900,
                ),
            ],
            &cfg,
        );

        let sections = index.all_apps_sections();
        let titles: Vec<&str> = sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, vec!["Recently added", "#", "B", "F", "Z"]);

        // Recently added must contain the exact 3 newest apps ordered newest-first
        let recent_names: Vec<&str> = sections[0].items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(recent_names, vec!["Zeta", "Firefox", "Btrfs Assistant"]);

        // Section B groups case-insensitively
        let b_names: Vec<&str> = sections[2].items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(b_names, vec!["btop++", "Btrfs Assistant"]);
    }

    #[test]
    fn builds_all_first_plus_populated_standard_and_custom_categories() {
        let mut cfg = LauncherConfig::default();
        cfg.custom_categories.push(CustomCategoryConfig {
            id: "pinned".to_string(),
            label: "Favorites".to_string(),
            icon: "starred-symbolic".to_string(),
            desktop_ids: vec!["firefox.desktop".to_string()],
        });

        let index = LauncherIndex::from_apps(
            vec![
                sample_app(
                    "firefox.desktop",
                    "Firefox",
                    vec![StandardCategory::Internet],
                ),
                sample_app("foot.desktop", "Foot", vec![StandardCategory::System]),
            ],
            &cfg,
        );

        assert_eq!(index.categories[0].id, CategoryId::All);
        assert_eq!(index.categories[0].count, 2);
        assert_eq!(
            index.categories[1].id,
            CategoryId::Custom("pinned".to_string())
        );
        assert_eq!(index.categories[1].count, 1);
        assert_eq!(
            index.categories[2].id,
            CategoryId::Standard(StandardCategory::Internet)
        );
        assert_eq!(
            index.categories[3].id,
            CategoryId::Standard(StandardCategory::System)
        );

        assert_eq!(index.items_for_category(&CategoryId::All).len(), 2);
        assert_eq!(
            index
                .items_for_category(&CategoryId::Standard(StandardCategory::Internet))
                .len(),
            1
        );
        assert_eq!(index.resolve_default_category(None, &cfg), CategoryId::All);

        let cat_sections = index.sections_for_grouping(AppGroupingMode::Categories);
        let cat_titles: Vec<&str> = cat_sections.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(cat_titles, vec!["Favorites", "Internet", "System"]);
        assert_eq!(
            cat_sections[1].icon_name.as_deref(),
            Some("applications-internet-symbolic")
        );
        assert_eq!(cat_sections[1].items.len(), 1);
        assert_eq!(cat_sections[1].items[0].id, "firefox.desktop");
        assert!(index.find_item_by_id("FIREFOX.DESKTOP").is_some());
    }
}
