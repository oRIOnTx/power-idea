//! Which catalog plugins are installed: `claude plugin list --json`, plus the versions in the
//! locally cloned marketplaces for "update available".

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::Deserialize;

use super::catalog::Entry;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    /// `name@marketplace`.
    pub id: String,
    #[serde(default)]
    pub version: Option<String>,
    /// user | project | local
    pub scope: String,
    #[serde(default)]
    pub enabled: bool,
    /// The project of a project or local install.
    #[serde(default)]
    pub project_path: Option<PathBuf>,
}

impl Installed {
    /// A user install applies everywhere; project and local ones only to their own project.
    fn applies_to(&self, project: Option<&Path>) -> bool {
        self.scope == "user" || self.project_path.as_deref().is_some_and(|p| Some(p) == project)
    }
}

/// `claude plugin list --json` output (an array).
pub fn parse_installed(json: &str) -> Result<Vec<Installed>> {
    serde_json::from_str(json).context("parsing `claude plugin list --json`")
}

/// `name → version` from a marketplace's `.claude-plugin/marketplace.json`; entries without a
/// version are left out (their updates cannot be detected).
pub fn marketplace_versions(json: &str) -> Result<HashMap<String, String>> {
    #[derive(Deserialize)]
    struct File {
        plugins: Vec<Plugin>,
    }
    #[derive(Deserialize)]
    struct Plugin {
        name: String,
        version: Option<String>,
    }
    let file: File = serde_json::from_str(json).context("parsing marketplace.json")?;
    Ok(file
        .plugins
        .into_iter()
        .filter_map(|p| Some((p.name, p.version?)))
        .collect())
}

/// `~/.claude/plugins/marketplaces/<name>/.claude-plugin/marketplace.json`
pub fn marketplace_file(claude_home: &Path, marketplace: &str) -> PathBuf {
    claude_home
        .join("plugins/marketplaces")
        .join(marketplace)
        .join(".claude-plugin/marketplace.json")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    NotInstalled,
    Installed {
        version: Option<String>,
        enabled: bool,
        scope: String,
    },
    UpdateAvailable {
        installed: String,
        latest: String,
        scope: String,
    },
}

impl Status {
    pub fn is_installed(&self) -> bool {
        !matches!(self, Self::NotInstalled)
    }

    pub fn scope(&self) -> Option<&str> {
        match self {
            Self::NotInstalled => None,
            Self::Installed { scope, .. } | Self::UpdateAvailable { scope, .. } => Some(scope),
        }
    }
}

/// What was found, for one project.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub installed: Vec<Installed>,
    /// marketplace → plugin name → version.
    pub latest: HashMap<String, HashMap<String, String>>,
}

impl Snapshot {
    pub fn status(&self, entry: &Entry, project: Option<&Path>) -> Status {
        let Some(id) = entry.plugin_id() else {
            return Status::NotInstalled;
        };
        // A project install beats a user one: it is the one Claude loads here.
        let found = self
            .installed
            .iter()
            .filter(|i| i.id == id && i.applies_to(project))
            .max_by_key(|i| i.scope != "user");
        let Some(found) = found else {
            return Status::NotInstalled;
        };
        let latest = self.latest.get(&entry.marketplace).and_then(|m| m.get(&entry.id));
        match (&found.version, latest) {
            (Some(installed), Some(latest)) if is_newer(latest, installed) => Status::UpdateAvailable {
                installed: installed.clone(),
                latest: latest.clone(),
                scope: found.scope.clone(),
            },
            _ => Status::Installed {
                version: found.version.clone(),
                enabled: found.enabled,
                scope: found.scope.clone(),
            },
        }
    }
}

/// Dotted numeric comparison; anything unparsable is never "newer".
fn is_newer(latest: &str, installed: &str) -> bool {
    let parse = |v: &str| -> Option<Vec<u64>> {
        v.split(['.', '-', '+'])
            .take(3)
            .map(|part| part.parse().ok())
            .collect()
    };
    match (parse(latest), parse(installed)) {
        (Some(latest), Some(installed)) => latest > installed,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::Catalog;

    const LIST: &str = r#"[
      {"id":"code-review@claude-plugins-official","version":"1.0.0","scope":"user","enabled":true,
       "installPath":"/x","mcpServers":{"a":{}}},
      {"id":"ruby-lsp@claude-plugins-official","version":"1.0.0","scope":"local","enabled":false,
       "projectPath":"/work/other"},
      {"id":"security-guidance@claude-plugins-official","version":"2.0.1","scope":"project","enabled":true,
       "projectPath":"/work/app"}
    ]"#;

    #[test]
    fn statuses_follow_scope_and_versions() {
        let catalog = Catalog::bundled().unwrap();
        let mut snapshot = Snapshot {
            installed: parse_installed(LIST).unwrap(),
            latest: HashMap::new(),
        };
        let versions =
            r#"{"plugins":[{"name":"security-guidance","version":"2.0.21"},{"name":"code-review"}]}"#;
        snapshot.latest.insert(
            "claude-plugins-official".into(),
            marketplace_versions(versions).unwrap(),
        );
        let here = Some(Path::new("/work/app"));
        let status = |id: &str| snapshot.status(catalog.get(id).unwrap(), here);
        assert!(matches!(
            status("code-review"),
            Status::Installed { enabled: true, .. }
        ));
        assert_eq!(
            status("ruby-lsp"),
            Status::NotInstalled,
            "local install of another project"
        );
        assert_eq!(
            status("security-guidance"),
            Status::UpdateAvailable {
                installed: "2.0.1".into(),
                latest: "2.0.21".into(),
                scope: "project".into()
            }
        );
        assert_eq!(status("bug-hunting"), Status::NotInstalled);
        assert_eq!(
            snapshot.status(catalog.get("security-guidance").unwrap(), None),
            Status::NotInstalled
        );
    }

    #[test]
    fn compares_versions() {
        assert!(is_newer("2.0.21", "2.0.3"));
        assert!(is_newer("1.1.0", "1.0.9"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("main", "1.0.0"));
    }
}
