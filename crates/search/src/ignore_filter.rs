//! Decides whether a changed path is noise for the file watcher: git-ignored
//! files, build/cache folders and editor temp files never touch the index.

use std::path::{Path, PathBuf};

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};

/// Folder names that are churn at any depth (caches, dependencies, VCS data).
const NOISY_DIR_NAMES: &[&str] = &[
    ".git",
    "node_modules",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".cache",
    ".gradle",
    ".idea",
    ".turbo",
    ".parcel-cache",
];

/// Folder names that are churn only directly under the project root.
const NOISY_ROOT_DIRS: &[&str] = &["target", "tmp", "log", ".power-idea"];

/// Git ignore rules plus well-known noise of one project.
#[derive(Debug, Clone)]
pub struct IgnoreFilter {
    root: PathBuf,
    exclude: Vec<String>,
    /// Deepest first, so a nested `.gitignore` overrides its parents like in git.
    matchers: Vec<Gitignore>,
    /// `core.excludesFile`; its rules have no base folder and match relative paths.
    global: Option<Gitignore>,
}

impl IgnoreFilter {
    /// Reads `.git/info/exclude`, the global gitignore and the given `.gitignore`
    /// files (paths relative to `root`, e.g. from [`crate::FileIndex::files`]).
    /// `exclude` are the project's excluded paths relative to `root`.
    pub fn new(root: &Path, exclude: &[String], gitignores: &[String]) -> Self {
        let mut nested: Vec<Gitignore> = gitignores
            .iter()
            .filter(|rel| rel.as_str() != ".gitignore")
            .filter_map(|rel| non_empty(Gitignore::new(root.join(rel)).0))
            .collect();
        nested.sort_by_key(|m| std::cmp::Reverse(m.path().components().count()));

        // Within one matcher the last matching line wins: `.gitignore` beats `info/exclude`.
        let mut builder = GitignoreBuilder::new(root);
        builder.add(root.join(".git/info/exclude"));
        builder.add(root.join(".gitignore"));
        nested.extend(builder.build().ok().and_then(non_empty));

        let exclude = exclude
            .iter()
            .map(|p| p.trim().trim_matches('/').to_string())
            .filter(|p| !p.is_empty())
            .collect();
        Self {
            root: root.to_path_buf(),
            exclude,
            matchers: nested,
            global: non_empty(Gitignore::global().0),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether a change of `path` (absolute) can be ignored. Paths outside the root are ignored.
    pub fn is_ignored(&self, path: &Path) -> bool {
        let Ok(rel) = path.strip_prefix(&self.root) else {
            return true;
        };
        if is_noise(rel) || self.exclude.iter().any(|ex| rel.starts_with(ex)) {
            return true;
        }
        // A removed path no longer exists; it then counts as a file, and folder
        // rules (`tmp/`) still match through its parents.
        let is_dir = path.is_dir();
        // `matched_path_or_any_parents` panics on paths outside the matcher's folder.
        let nested = self.matchers.iter().filter(|m| path.starts_with(m.path()));
        for matcher in nested {
            match matcher.matched_path_or_any_parents(path, is_dir) {
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
                Match::None => {}
            }
        }
        self.global
            .as_ref()
            .is_some_and(|g| g.matched_path_or_any_parents(rel, is_dir).is_ignore())
    }
}

fn non_empty(matcher: Gitignore) -> Option<Gitignore> {
    (!matcher.is_empty()).then_some(matcher)
}

/// Built-in noise: cache folders and editor temp files (`a.rs~`, `.a.rs.swp`, `.#a.rs`, …).
fn is_noise(rel: &Path) -> bool {
    let mut names = rel.components().map(|c| c.as_os_str().to_string_lossy());
    let Some(first) = names.next() else {
        return false;
    };
    if NOISY_ROOT_DIRS.contains(&first.as_ref()) {
        return true;
    }
    let mut last = first;
    for name in names {
        if NOISY_DIR_NAMES.contains(&last.as_ref()) {
            return true;
        }
        last = name;
    }
    NOISY_DIR_NAMES.contains(&last.as_ref()) || is_temp_file_name(&last)
}

fn is_temp_file_name(name: &str) -> bool {
    const SUFFIXES: &[&str] = &["~", ".swp", ".swx", ".swo", ".tmp", ".crdownload", ".part"];
    name == ".DS_Store"
        || name == "4913" // vim's write-permission probe
        || name.starts_with(".#")
        || SUFFIXES.iter().any(|s| name.ends_with(s))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::IgnoreFilter;

    struct Dir(PathBuf);

    impl Dir {
        fn new() -> Self {
            static N: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "power-idea-ignore-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn write(&self, rel: &str, content: &str) {
            let path = self.0.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn follows_gitignore_files() {
        let dir = Dir::new();
        dir.write(".gitignore", "coverage/\n*.log\n");
        dir.write("web/.gitignore", "dist\n!keep.log\n");
        let gitignores = [".gitignore".to_string(), "web/.gitignore".to_string()];
        let filter = IgnoreFilter::new(&dir.0, &["vendor/".to_string()], &gitignores);
        let ignored = |rel: &str| filter.is_ignored(&dir.0.join(rel));

        assert!(ignored("coverage/index.html"));
        assert!(ignored("deep/run.log"));
        assert!(ignored("web/dist/app.js"));
        assert!(ignored("vendor/gem.rb"));
        assert!(!ignored("web/keep.log"), "nested whitelist wins");
        assert!(!ignored("src/main.rs"));
        assert!(!ignored("dist/app.js"), "nested rules stay in their folder");
        assert!(filter.is_ignored(&PathBuf::from("/elsewhere/a.rs")));
    }

    #[test]
    fn drops_builtin_noise() {
        let dir = Dir::new();
        let filter = IgnoreFilter::new(&dir.0, &[], &[]);
        let ignored = |rel: &str| filter.is_ignored(&dir.0.join(rel));

        for rel in [
            ".git/index",
            "target/debug/x",
            "tmp/cache/a",
            "web/node_modules/x/index.js",
            "app/__pycache__/m.pyc",
            "src/.main.rs.swp",
            "src/main.rs~",
            "src/.#main.rs",
            "src/4913",
            "web/node_modules",
        ] {
            assert!(ignored(rel), "{rel}");
        }
        for rel in ["src/main.rs", "src/target/a.rs", "docs/log/a.md", "src"] {
            assert!(!ignored(rel), "{rel}");
        }
    }
}
