//! Security check of Claude Code's configuration: the user's `~/.claude` files and a project's
//! `.claude/`, `CLAUDE.md` and `.mcp.json`. Reads only; fixes live in `fix` and run on request.

mod secrets;
mod settings;
mod text;

pub mod fix;
pub mod repair;
pub mod trust;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

pub use settings::Scope;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Shown on the settings page only.
    Info,
    /// Raises a notification.
    Warning,
    Critical,
}

/// What a button can do about a finding, on request. `AddRules` and `HardenSettings` write the
/// user's `~/.claude`; `RepairJson`, `SecureFile` and `RemoveRules` write the finding's own file;
/// `TrustCommands` writes only the IDE's trust list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fix {
    /// Append the security rules template to `~/.claude/CLAUDE.md`.
    AddRules,
    /// Merge the hardened settings template into `~/.claude/settings.json`.
    HardenSettings,
    /// Remove comments and trailing commas from the finding's file (any scope).
    RepairJson,
    /// Turn the sandbox on and the bypass switches off in the finding's file (any scope).
    SecureFile,
    /// Remove the risky `permissions.allow` rules from the finding's file (any scope).
    RemoveRules,
    /// Remember the finding file's hook commands as reviewed, until they change.
    TrustCommands,
}

/// One rule or command a finding is about, and where it is in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub text: String,
    /// Zero-based line in the finding's file; `None` when the text was not found verbatim.
    pub line: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    /// The file the finding is about (opened by "Open").
    pub file: PathBuf,
    pub title: String,
    pub detail: String,
    /// The rules or commands behind the finding, listed one per line.
    pub items: Vec<Item>,
    pub fix: Option<Fix>,
}

impl Finding {
    fn new(severity: Severity, file: &Path, title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            severity,
            file: file.to_path_buf(),
            title: title.into(),
            detail: detail.into(),
            items: Vec::new(),
            fix: None,
        }
    }

    fn fix(mut self, fix: Fix) -> Self {
        self.fix = Some(fix);
        self
    }

    fn items(mut self, items: Vec<Item>) -> Self {
        self.items = items;
        self
    }
}

/// Where Claude Code's files are.
#[derive(Debug, Clone)]
pub struct Sources {
    /// `~/.claude` (or `CLAUDE_CONFIG_DIR`).
    pub claude_home: PathBuf,
    pub project: Option<PathBuf>,
    /// The trust list of reviewed hook commands (`trust::TRUST_FILE` in the IDE's Claude folder).
    pub trust_file: Option<PathBuf>,
}

/// Reads every file and returns the findings, most severe first.
pub fn run(sources: &Sources) -> Vec<Finding> {
    let home = &sources.claude_home;
    let mut layers = vec![load_settings(Scope::User, &home.join("settings.json"))];
    if let Some(root) = &sources.project {
        layers.push(load_settings(Scope::Project, &root.join(".claude/settings.json")));
        layers.push(load_settings(
            Scope::Local,
            &root.join(".claude/settings.local.json"),
        ));
    }
    let mut findings = Vec::new();
    for layer in &mut layers {
        findings.append(&mut layer.findings);
    }
    let parsed: Vec<settings::Layer> = layers.into_iter().filter_map(|l| l.layer).collect();
    let trusted = trust::load(sources.trust_file.as_deref());
    findings.extend(settings::check(&parsed, &home.join("settings.json"), &trusted));

    let global_rules = home.join("CLAUDE.md");
    findings.extend(text::check_global_rules(
        &global_rules,
        read(&global_rules).as_deref(),
    ));
    if let Some(root) = &sources.project {
        for name in ["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"] {
            let path = root.join(name);
            if let Some(content) = read(&path) {
                findings.extend(text::check_secrets(&path, &content));
            }
        }
        let mcp = root.join(".mcp.json");
        if let Some(content) = read(&mcp) {
            findings.extend(text::check_mcp(&mcp, &content));
        }
    }
    findings.sort_by_key(|f| std::cmp::Reverse(f.severity));
    findings
}

/// Findings worth a notification.
pub fn notable(findings: &[Finding]) -> impl Iterator<Item = &Finding> {
    findings.iter().filter(|f| f.severity >= Severity::Warning)
}

struct Loaded {
    layer: Option<settings::Layer>,
    findings: Vec<Finding>,
}

fn load_settings(scope: Scope, path: &Path) -> Loaded {
    let Some(content) = read(path) else {
        return Loaded {
            layer: None,
            findings: Vec::new(),
        };
    };
    match serde_json::from_str::<Value>(&content) {
        Ok(value) => Loaded {
            layer: Some(settings::Layer {
                scope,
                path: path.to_path_buf(),
                value,
                text: content,
            }),
            findings: Vec::new(),
        },
        Err(err) => Loaded {
            layer: None,
            findings: vec![
                Finding::new(
                    Severity::Warning,
                    path,
                    format!("{} is not valid JSON", scope.label()),
                    format!(
                        "Claude Code may ignore it, with every rule in it: {err} ({}).",
                        path.display()
                    ),
                )
                .fix(Fix::RepairJson),
            ],
        },
    }
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pi-audit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn empty_home_asks_for_sandbox_and_rules() {
        let home = temp("empty");
        let findings = run(&Sources {
            claude_home: home.clone(),
            project: None,
            trust_file: None,
        });
        assert!(findings.iter().any(|f| f.fix == Some(Fix::HardenSettings)));
        assert!(findings.iter().any(|f| f.fix == Some(Fix::AddRules)));
        assert!(notable(&findings).count() >= 2);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn hardened_home_has_nothing_notable() {
        let home = temp("hardened");
        fs::write(home.join("settings.json"), fix::SETTINGS_TEMPLATE).unwrap();
        fs::write(home.join("CLAUDE.md"), fix::RULES_TEMPLATE).unwrap();
        let findings = run(&Sources {
            claude_home: home.clone(),
            project: None,
            trust_file: None,
        });
        assert_eq!(notable(&findings).count(), 0, "{findings:#?}");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn project_files_are_checked() {
        let (home, root) = (temp("p-home"), temp("p-root"));
        fs::write(home.join("settings.json"), fix::SETTINGS_TEMPLATE).unwrap();
        fs::create_dir_all(root.join(".claude")).unwrap();
        fs::write(
            root.join(".claude/settings.json"),
            r#"{"sandbox":{"enabled":false},"env":{"GITHUB_TOKEN":"ghp_abcdefghijklmnopqrstuvwxyz0123456789"}}"#,
        )
        .unwrap();
        fs::write(root.join(".claude/settings.local.json"), "{ broken").unwrap();
        let findings = run(&Sources {
            claude_home: home.clone(),
            project: Some(root.clone()),
            trust_file: None,
        });
        let titles: Vec<&str> = findings.iter().map(|f| f.title.as_str()).collect();
        assert_eq!(findings[0].severity, Severity::Critical, "{titles:?}");
        assert!(
            titles.iter().any(|t| t.contains("turns the sandbox off")),
            "{titles:?}"
        );
        assert!(
            titles.contains(&".claude/settings.local.json is not valid JSON"),
            "{titles:?}"
        );
        assert!(
            findings.iter().all(|f| !f.detail.contains("ghp_")),
            "secret values are never shown"
        );
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&root);
    }
}
