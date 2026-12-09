//! The result sources. Each lives in its own file; add one line to [`all`] to plug it in.

use std::sync::Arc;

use gpui::App;

use super::{Item, Outcome, Provider};
use crate::explorer::Services;

/// Every provider, in the order their groups are listed.
pub(super) fn all(services: &Services) -> Vec<Arc<dyn Provider>> {
    let mut all: Vec<Arc<dyn Provider>> = vec![
        Arc::new(Arke),
        Arc::new(super::apps::AppsProvider::new()),
        Arc::new(super::sys::SysProvider::new()),
        Arc::new(super::files::FileProvider::new(services.clone())),
    ];
    all.push(Arc::new(crate::shot::ShotProvider));
    all.extend(super::tools::all());
    all.push(Arc::new(super::ask::AskProvider));
    all
}

/// Arke's own commands, so the list is never empty while the other sources are written.
struct Arke;

impl Provider for Arke {
    fn name(&self) -> &'static str {
        "Arke"
    }

    fn search(&self, query: &str) -> Vec<Item> {
        let q = query.trim().to_lowercase();
        let rows = [
            ("quit", "Thoát Arke", "quit exit thoat"),
        ];
        rows.iter()
            .filter(|(_, title, kw)| {
                !q.is_empty() && (title.to_lowercase().contains(&q) || kw.contains(&q))
            })
            .map(|(id, title, _)| Item {
                id: (*id).to_owned(),
                title: (*title).to_owned(),
                subtitle: "Arke".to_owned(),
                score: 100,
                ..Item::default()
            })
            .collect()
    }

    fn run(&self, item: &Item, cx: &mut App) -> Outcome {
        if item.id == "quit" {
            cx.quit();
        }
        Outcome::Close
    }
}
