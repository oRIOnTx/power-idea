//! Constant-time questions about a status: the kind of one file and whether a
//! folder holds changes, so the project tree stays fast with thousands of
//! untracked files.

use std::collections::{HashMap, HashSet};

use crate::{ChangeKind, FileChange};

/// Built once per status; answers per-row lookups without scanning the changes.
#[derive(Debug, Clone, Default)]
pub struct StatusLookup {
    kinds: HashMap<String, ChangeKind>,
    /// Folders (repo paths, no trailing `/`) containing a change that is not a deletion.
    dirs: HashSet<String>,
}

impl StatusLookup {
    pub fn new(changes: &[FileChange]) -> Self {
        let mut lookup = Self::default();
        for change in changes {
            lookup.kinds.insert(change.path.clone(), change.kind);
            if change.kind == ChangeKind::Deleted {
                continue;
            }
            let mut path = change.path.as_str();
            while let Some((parent, _)) = path.rsplit_once('/') {
                // Parents of an already seen folder are in the set too.
                if !lookup.dirs.insert(parent.to_string()) {
                    break;
                }
                path = parent;
            }
        }
        lookup
    }

    pub fn kind(&self, path: &str) -> Option<ChangeKind> {
        self.kinds.get(path).copied()
    }

    pub fn dir_has_changes(&self, dir: &str) -> bool {
        self.dirs.contains(dir.trim_end_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::StatusLookup;
    use crate::{ChangeKind, FileChange};

    fn change(path: &str, kind: ChangeKind) -> FileChange {
        FileChange {
            path: path.into(),
            orig_path: None,
            kind,
            staged: false,
        }
    }

    #[test]
    fn answers_files_and_folders() {
        let lookup = StatusLookup::new(&[
            change("storage/a/1.png", ChangeKind::Untracked),
            change("storage/a/2.png", ChangeKind::Untracked),
            change("app/models/user.rb", ChangeKind::Modified),
            change("old/gone.rb", ChangeKind::Deleted),
        ]);
        assert_eq!(lookup.kind("app/models/user.rb"), Some(ChangeKind::Modified));
        assert_eq!(lookup.kind("app/models"), None);
        for dir in ["storage", "storage/a", "app", "app/models/"] {
            assert!(lookup.dir_has_changes(dir), "{dir}");
        }
        assert!(!lookup.dir_has_changes("old"), "deletions do not mark folders");
        assert!(!lookup.dir_has_changes("stor"));
    }
}
