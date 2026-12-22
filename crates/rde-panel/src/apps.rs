//! Application list for the menu and icons for the window list.

use rde_common::desktop::{self, App};
use slint::Image;
use std::collections::HashMap;

/// Freedesktop main categories for each entry of the menu's category list.
const CATEGORIES: [&[&str]; 10] = [
    &[],
    &["Utility"],
    &["Network"],
    &["Office"],
    &["Graphics"],
    &["AudioVideo", "Audio", "Video"],
    &["Game"],
    &["Development"],
    &["System"],
    &["Settings"],
];

pub fn in_category(app: &App, category: usize) -> bool {
    match CATEGORIES.get(category) {
        None | Some([]) => true,
        Some(names) => app.categories.iter().any(|c| names.contains(&c.as_str())),
    }
}

/// Indices of matching apps. Names that start with the text come first.
pub fn search(apps: &[App], text: &str) -> Vec<usize> {
    let text = text.trim().to_lowercase();
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut hits: Vec<(u8, usize)> = apps
        .iter()
        .enumerate()
        .filter(|(_, app)| words.iter().all(|word| app.search.contains(word)))
        .map(|(index, app)| {
            let name = app.name.to_lowercase();
            let rank = if name.starts_with(&text) {
                0
            } else if name.contains(&text) {
                1
            } else {
                2
            };
            (rank, index)
        })
        .collect();
    hits.sort_unstable();
    hits.into_iter().map(|(_, index)| index).collect()
}

pub fn load_icon(name: &str) -> Option<Image> {
    Image::load_from_path(&desktop::find_icon(name, 48)?).ok()
}

/// Icons of running programs, looked up once per `app_id`.
#[derive(Default)]
pub struct TaskIcons(HashMap<String, Option<Image>>);

impl TaskIcons {
    pub fn get(&mut self, app_id: &str, apps: impl FnOnce() -> Vec<App>) -> Option<Image> {
        if let Some(known) = self.0.get(app_id) {
            return known.clone();
        }
        let wanted = app_id.to_lowercase();
        let icon = apps()
            .into_iter()
            .find(|app| {
                let id = app.id.to_lowercase();
                id == wanted || id.rsplit('.').next() == Some(&wanted)
            })
            .and_then(|app| load_icon(&app.icon))
            .or_else(|| load_icon(app_id));
        self.0.insert(app_id.into(), icon.clone());
        icon
    }

    /// Forgets programs that are no longer running.
    pub fn retain(&mut self, running: impl Fn(&str) -> bool) {
        self.0.retain(|app_id, _| running(app_id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, extra: &str, category: &str) -> App {
        App {
            name: name.into(),
            search: format!("{}\n{extra}", name.to_lowercase()),
            categories: vec![category.into()],
            ..Default::default()
        }
    }

    #[test]
    fn best_match_first() {
        let apps = [
            app("Disk Editor", "", "System"),
            app("Paint", "photo editor", "Graphics"),
            app("Editor", "", "Utility"),
        ];
        assert_eq!(search(&apps, "EDIT"), [2, 0, 1]);
        assert_eq!(search(&apps, "editor photo"), [1]);
        assert!(search(&apps, "zzz").is_empty());
        assert_eq!(search(&apps, "").len(), 3);
    }

    #[test]
    fn categories() {
        assert!(in_category(&app("a", "", "Video"), 5));
        assert!(!in_category(&app("a", "", "Video"), 1));
        assert!(in_category(&app("a", "", ""), 0));
    }
}
