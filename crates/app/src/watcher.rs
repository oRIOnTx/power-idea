//! Classifies file system events of a project folder, so the tree, search
//! index and clean editors can follow changes made outside the IDE
//! (terminal, `git pull`, AI agents).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use notify::EventKind;
use notify::event::ModifyKind;
use search::IgnoreFilter;

/// What a batch of events changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Files or folders that were created, removed or renamed.
    pub structure: BTreeSet<PathBuf>,
    /// Files whose content may have changed.
    pub files: BTreeSet<PathBuf>,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.structure.is_empty() && self.files.is_empty()
    }

    /// Adds one event; git-ignored paths, noise and paths outside the project are dropped.
    pub fn add(&mut self, filter: &IgnoreFilter, kind: EventKind, paths: &[PathBuf]) {
        if matches!(kind, EventKind::Access(_)) {
            return;
        }
        let paths = paths.iter().filter(|p| !filter.is_ignored(p));
        match kind {
            EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Metadata(_)) => {
                self.files.extend(paths.cloned());
            }
            // Create/remove/rename, and FSEvents' coarse "something changed".
            _ => {
                for path in paths {
                    self.structure.insert(path.clone());
                    self.files.insert(path.clone());
                }
            }
        }
    }

    /// A `.gitignore` changed: what is indexed may change anywhere, so the index is rebuilt.
    pub fn touches_ignore_rules(&self) -> bool {
        self.structure
            .iter()
            .chain(&self.files)
            .any(|p| p.file_name().is_some_and(|n| n == ".gitignore"))
    }

    /// Whether a created or removed entry sits in a folder the Project tree shows
    /// (the root or an expanded folder, `expanded` holding root-relative paths).
    pub fn touches_visible_tree(&self, root: &Path, expanded: &HashSet<String>) -> bool {
        self.structure.iter().any(|path| {
            let Some(parent) = path.parent().and_then(|p| p.strip_prefix(root).ok()) else {
                return false;
            };
            let parent = parent.to_string_lossy().replace('\\', "/");
            parent.is_empty() || expanded.contains(&parent)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    use notify::EventKind;
    use notify::event::{CreateKind, DataChange, ModifyKind};
    use search::IgnoreFilter;

    use super::Changes;

    #[test]
    fn classifies_events() {
        let root = Path::new("/p");
        let filter = IgnoreFilter::new(root, &["vendor".to_string()], &[]);
        let mut changes = Changes::default();
        let edit = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        changes.add(&filter, edit, &[PathBuf::from("/p/src/a.rs")]);
        assert!(changes.structure.is_empty());
        assert!(changes.files.contains(Path::new("/p/src/a.rs")));

        // Noise, exclusions and paths outside the project are dropped.
        let create = EventKind::Create(CreateKind::File);
        for path in [
            "/p/.git/index",
            "/p/target/x",
            "/p/vendor/gem.rb",
            "/other/b.rs",
            "/p/web/node_modules/x.js",
            "/p/src/.a.rs.swp",
        ] {
            changes.add(&filter, create, &[PathBuf::from(path)]);
        }
        assert!(changes.structure.is_empty());

        changes.add(&filter, create, &[PathBuf::from("/p/new.rs")]);
        assert!(changes.structure.len() == 1 && changes.files.len() == 2);
        assert!(!changes.touches_ignore_rules());
        changes.add(&filter, edit, &[PathBuf::from("/p/web/.gitignore")]);
        assert!(changes.touches_ignore_rules());
    }

    #[test]
    fn refreshes_tree_only_for_visible_folders() {
        let root = Path::new("/p");
        let expanded: HashSet<String> = ["app".to_string(), "app/models".to_string()].into();
        let visible = |path: &str| {
            Changes {
                structure: [PathBuf::from(path)].into(),
                ..Changes::default()
            }
            .touches_visible_tree(root, &expanded)
        };

        assert!(visible("/p/new.rs"));
        assert!(visible("/p/app/models/user.rb"));
        assert!(!visible("/p/storage/ab/cd/blob"));
        assert!(!visible("/p/app/views/x.erb"));
    }
}
