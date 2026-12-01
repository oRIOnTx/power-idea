//! What the page shows: the selected view (All, Starter pack, a category), search and filters.

use super::catalog::{Catalog, Category, Entry, Kind, Source, Tier};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    All,
    /// Essential plugins only.
    Starter,
    Category(Category),
}

impl View {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Starter => "Starter pack",
            Self::Category(category) => category.label(),
        }
    }

    fn includes(self, entry: &Entry) -> bool {
        match self {
            Self::All => true,
            Self::Starter => is_starter(entry),
            Self::Category(category) => entry.category == category,
        }
    }
}

fn is_starter(entry: &Entry) -> bool {
    entry.tier == Tier::Essential && entry.kind == Kind::Plugin
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub view: View,
    pub text: String,
    pub tier: Option<Tier>,
    pub source: Option<Source>,
    /// `Some(true)`: installed only; `Some(false)`: not installed only.
    pub installed: Option<bool>,
}

impl Query {
    /// Filters other than the view are set.
    pub fn is_narrowed(&self) -> bool {
        !self.text.trim().is_empty()
            || self.tier.is_some()
            || self.source.is_some()
            || self.installed.is_some()
    }

    fn matches(&self, entry: &Entry, installed: bool) -> bool {
        self.view.includes(entry)
            && self.tier.is_none_or(|t| t == entry.tier)
            && self.source.is_none_or(|s| s == entry.source)
            && self
                .installed
                .is_none_or(|want| want == installed && entry.kind == Kind::Plugin)
            && matches_text(entry, &self.text)
    }
}

/// Every word of `text` appears in the entry's name, id, texts, requirements or category.
fn matches_text(entry: &Entry, text: &str) -> bool {
    let haystack = format!(
        "{} {} {} {} {} {}",
        entry.name,
        entry.id,
        entry.description,
        entry.why_it_matters,
        entry.requires,
        entry.category.label()
    )
    .to_lowercase();
    text.to_lowercase()
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

/// The entries `query` selects, essentials first, in catalog order otherwise.
pub fn filter<'a>(catalog: &'a Catalog, query: &Query, installed: impl Fn(&Entry) -> bool) -> Vec<&'a Entry> {
    let mut entries: Vec<&Entry> = catalog
        .entries
        .iter()
        .filter(|e| query.matches(e, installed(e)))
        .collect();
    entries.sort_by_key(|e| e.tier);
    entries
}

/// Entries per view, for the navigation counts.
pub fn count(catalog: &Catalog, view: View) -> usize {
    catalog.entries.iter().filter(|e| view.includes(e)).count()
}

/// The Starter pack: essential plugins, in catalog order.
pub fn starter(catalog: &Catalog) -> Vec<&Entry> {
    catalog.entries.iter().filter(|e| is_starter(e)).collect()
}

/// Plugins made for the project's stacks (language servers first), then essentials still missing.
pub fn for_project<'a>(
    catalog: &'a Catalog,
    stacks: &[&str],
    installed: impl Fn(&Entry) -> bool,
    limit: usize,
) -> Vec<&'a Entry> {
    let plugins = || catalog.entries.iter().filter(|e| e.kind == Kind::Plugin);
    let mut picked: Vec<&Entry> = plugins()
        .filter(|e| !e.fits_any_stack() && e.matches_stack(stacks))
        .collect();
    picked.sort_by_key(|e| (e.category != Category::Lsp, e.tier));
    picked.extend(plugins().filter(|e| is_starter(e) && !installed(e)));
    picked.truncate(limit);
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(entries: &[&Entry]) -> Vec<String> {
        entries.iter().map(|e| e.id.clone()).collect()
    }

    #[test]
    fn views_and_filters() {
        let catalog = Catalog::bundled().unwrap();
        let none = |_: &Entry| false;
        let all = filter(&catalog, &Query::default(), none);
        assert_eq!(all.len(), catalog.entries.len());
        assert_eq!(all[0].tier, Tier::Essential, "essentials first");

        let starter = Query {
            view: View::Starter,
            ..Query::default()
        };
        let starter_ids = ids(&filter(&catalog, &starter, none));
        assert!(starter_ids.contains(&"security-guidance".to_string()));
        assert_eq!(starter_ids, ids(&super::starter(&catalog)));

        let lsp = Query {
            view: View::Category(Category::Lsp),
            text: "RUBY".into(),
            ..Query::default()
        };
        assert_eq!(ids(&filter(&catalog, &lsp, none)), ["ruby-lsp"]);

        let community = Query {
            source: Some(Source::Community),
            ..Query::default()
        };
        assert!(
            filter(&catalog, &community, none)
                .iter()
                .all(|e| e.source == Source::Community)
        );

        let is_review = |e: &Entry| e.id == "code-review";
        let installed = Query {
            installed: Some(true),
            ..Query::default()
        };
        assert_eq!(ids(&filter(&catalog, &installed, is_review)), ["code-review"]);
        let missing = Query {
            installed: Some(false),
            ..Query::default()
        };
        let missing = ids(&filter(&catalog, &missing, is_review));
        assert!(
            !missing.contains(&"code-review".to_string()) && !missing.contains(&"bug-hunting".to_string())
        );
        assert_eq!(count(&catalog, View::All), catalog.entries.len());
    }

    #[test]
    fn project_recommendations_follow_the_stack() {
        let catalog = Catalog::bundled().unwrap();
        let picked = ids(&for_project(&catalog, &["rust"], |_| false, 6));
        assert_eq!(picked[0], "rust-analyzer-lsp");
        assert!(picked.contains(&"security-guidance".to_string()));
        let web = ids(&for_project(
            &catalog,
            &["ruby"],
            |e| e.tier == Tier::Essential,
            10,
        ));
        assert_eq!(web[0], "ruby-lsp");
        assert!(web.contains(&"playwright".to_string()));
        assert!(
            !web.contains(&"code-review".to_string()),
            "installed essentials are left out"
        );
    }
}
