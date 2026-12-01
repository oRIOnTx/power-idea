//! Spots untracked folders that look like caches, dependencies or uploads
//! (thousands of files, or a well-known name) so the IDE can offer to add
//! them to `.gitignore` with one click.

use std::collections::HashMap;

use crate::{ChangeKind, FileChange};

/// Folder names that are almost never meant to be committed.
const KNOWN_NOISE: &[&str] = &[
    "node_modules",
    "bower_components",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".venv",
    "venv",
    ".tox",
    ".cache",
    ".gradle",
    ".next",
    ".nuxt",
    ".turbo",
    ".parcel-cache",
    ".sass-cache",
    "coverage",
    "tmp",
    "log",
    "logs",
    "storage",
    "target",
    "dist",
    "build",
    "out",
    "packs",
    "packs-test",
    "bundle",
    "DerivedData",
    "Pods",
];

/// A known-name folder is suggested from this many untracked files.
const KNOWN_MIN_FILES: usize = 10;
/// Any other folder is suggested from this many untracked files.
const BULK_MIN_FILES: usize = 1000;
/// Source folders are never suggested as a whole; their subfolders may be.
const SOURCE_DIRS: &[&str] = &[
    "src", "app", "lib", "test", "tests", "spec", "config", "db", "docs",
];
const MAX_HINTS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoreHint {
    /// Repo-relative folder, without a trailing `/`.
    pub dir: String,
    /// Untracked files under it.
    pub files: usize,
}

impl IgnoreHint {
    /// The `.gitignore` line, anchored to the repo root.
    pub fn rule(&self) -> String {
        format!("/{}/", self.dir)
    }
}

/// Untracked folders worth ignoring, largest first.
pub fn ignore_hints(changes: &[FileChange]) -> Vec<IgnoreHint> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for change in changes.iter().filter(|c| c.kind == ChangeKind::Untracked) {
        let mut path = change.path.as_str();
        while let Some((parent, _)) = path.rsplit_once('/') {
            *counts.entry(parent).or_default() += 1;
            path = parent;
        }
    }
    let mut dirs: Vec<(&str, usize)> = counts
        .into_iter()
        .filter(|(dir, n)| worth_ignoring(dir, *n))
        .collect();
    // Shallow folders first, so a subfolder of a suggested one is skipped.
    dirs.sort_by_key(|(dir, _)| (dir.matches('/').count(), *dir));
    let mut hints: Vec<IgnoreHint> = Vec::new();
    for (dir, files) in dirs {
        if hints.iter().any(|h| dir.starts_with(&format!("{}/", h.dir))) {
            continue;
        }
        hints.push(IgnoreHint {
            dir: dir.to_string(),
            files,
        });
    }
    hints.sort_by(|a, b| b.files.cmp(&a.files).then_with(|| a.dir.cmp(&b.dir)));
    hints.truncate(MAX_HINTS);
    hints
}

fn worth_ignoring(dir: &str, files: usize) -> bool {
    let name = dir.rsplit('/').next().unwrap_or(dir);
    if KNOWN_NOISE.contains(&name) {
        return files >= KNOWN_MIN_FILES;
    }
    files >= BULK_MIN_FILES && !SOURCE_DIRS.contains(&name)
}

/// `.gitignore` text with `rule` appended on its own line, or `None` if it is already there.
pub fn append_ignore_rule(existing: &str, rule: &str) -> Option<String> {
    let bare = rule.trim_matches('/');
    let present = existing.lines().map(str::trim).any(|line| {
        let line = line.trim_end_matches("/*").trim_matches('/');
        line == bare
    });
    if present {
        return None;
    }
    let mut text = existing.to_string();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(rule);
    text.push('\n');
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::{IgnoreHint, append_ignore_rule, ignore_hints};
    use crate::{ChangeKind, FileChange};

    fn untracked(path: String) -> FileChange {
        FileChange {
            path,
            orig_path: None,
            kind: ChangeKind::Untracked,
            staged: false,
        }
    }

    #[test]
    fn suggests_bulk_and_known_folders() {
        let mut changes: Vec<FileChange> = (0..1500)
            .map(|i| untracked(format!("data/uploads/{}/{i}.png", i % 7)))
            .collect();
        changes.extend((0..12).map(|i| untracked(format!("web/node_modules/x/{i}.js"))));
        changes.extend((0..3).map(|i| untracked(format!("tmp/{i}.txt"))));
        changes.extend((0..1200).map(|i| untracked(format!("app/models/gen_{i}.rb"))));
        changes.push(FileChange {
            kind: ChangeKind::Modified,
            ..untracked("README.md".into())
        });

        let hints = ignore_hints(&changes);
        assert_eq!(
            hints,
            vec![
                IgnoreHint {
                    dir: "data".into(),
                    files: 1500
                },
                IgnoreHint {
                    dir: "app/models".into(),
                    files: 1200
                },
                IgnoreHint {
                    dir: "web/node_modules".into(),
                    files: 12
                },
            ]
        );
        assert_eq!(hints.first().map(IgnoreHint::rule).as_deref(), Some("/data/"));
    }

    #[test]
    fn appends_rule_once() {
        assert_eq!(
            append_ignore_rule("", "/storage/").as_deref(),
            Some("/storage/\n")
        );
        assert_eq!(
            append_ignore_rule("/tmp", "/storage/").as_deref(),
            Some("/tmp\n/storage/\n")
        );
        assert_eq!(append_ignore_rule("/storage/*\n", "/storage/"), None);
        assert_eq!(append_ignore_rule("storage\n", "/storage/"), None);
    }
}
