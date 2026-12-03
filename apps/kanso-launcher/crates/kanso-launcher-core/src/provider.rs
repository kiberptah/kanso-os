use crate::category::{CategoryDescriptor, CategoryId, StandardCategory};
use crate::config::LauncherConfig;
use crate::desktop::{discover_desktop_apps, DesktopApp};
use crate::model::{ItemKind, LaunchAction, LauncherItem};
use std::collections::HashSet;
use std::path::PathBuf;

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

            let subtitle = app
                .comment
                .clone()
                .or_else(|| app.generic_name.clone())
                .filter(|s| !s.eq_ignore_ascii_case(&app.name));

            items.push(LauncherItem {
                id: app.desktop_id.clone(),
                kind: ItemKind::Application,
                title: app.name.clone(),
                subtitle,
                icon: app.icon.clone(),
                categories: cats,
                desktop_path: Some(app.desktop_path.clone()),
                action: LaunchAction::ExecCommand {
                    argv,
                    working_dir: app.working_dir.clone(),
                },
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
        }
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
    }
}
