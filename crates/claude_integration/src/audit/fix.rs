//! Fixes the user asks for: the security rules appended to `~/.claude/CLAUDE.md` and the
//! hardened settings merged into `~/.claude/settings.json`. Templates can be replaced by files of
//! the same name in the IDE's Claude folder; project files are never written.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde_json::Value;

/// Marks the appended rules, so they are added once (lowercase: matched in lowercased text).
pub const RULES_MARKER: &str = "<!-- power-idea:security-rules -->";
pub const RULES_TEMPLATE: &str = include_str!("../../templates/security-rules.md");
pub const SETTINGS_TEMPLATE: &str = include_str!("../../templates/security-settings.json");
/// Override files in the IDE's Claude folder (`<config>/claude`).
pub const RULES_FILE: &str = "security-rules.md";
pub const SETTINGS_FILE: &str = "security-settings.json";
/// The settings file as it was before the last fix.
const BACKUP_SUFFIX: &str = ".power-idea.bak";

/// The rules template: the user's own file when there is one, else the built-in one.
pub fn rules_template(ide_claude_dir: &Path) -> String {
    let mut text =
        fs::read_to_string(ide_claude_dir.join(RULES_FILE)).unwrap_or_else(|_| RULES_TEMPLATE.into());
    if !text.to_lowercase().contains(RULES_MARKER) {
        text = format!("{RULES_MARKER}\n{text}");
    }
    text
}

pub fn settings_template(ide_claude_dir: &Path) -> Result<Value> {
    let path = ide_claude_dir.join(SETTINGS_FILE);
    let text = fs::read_to_string(&path).unwrap_or_else(|_| SETTINGS_TEMPLATE.into());
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

/// Appends `template` to `claude_md` unless it already carries the marker. Returns whether it wrote.
pub fn add_rules(claude_md: &Path, template: &str) -> Result<bool> {
    let current = match fs::read_to_string(claude_md) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(err).with_context(|| format!("reading {}", claude_md.display())),
    };
    if current.to_lowercase().contains(RULES_MARKER) {
        return Ok(false);
    }
    let separator = match current.as_str() {
        "" => "",
        text if text.ends_with("\n\n") => "",
        text if text.ends_with('\n') => "\n",
        _ => "\n\n",
    };
    let text = format!("{current}{separator}{}\n", template.trim_end());
    write_atomic(claude_md, &text)?;
    Ok(true)
}

/// Merges `template` into the settings file (lists gain the missing entries, values in the
/// template win), keeping a backup of the previous file. An invalid file is left untouched.
/// Returns what changed, one line per setting (empty: nothing was written).
pub fn harden_settings(settings_json: &Path, template: &Value) -> Result<Vec<String>> {
    let current = match fs::read_to_string(settings_json) {
        Ok(text) => Some(text),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(err).with_context(|| format!("reading {}", settings_json.display())),
    };
    let mut value: Value = match &current {
        Some(text) => serde_json::from_str(text)
            .with_context(|| format!("{} is not valid JSON; fix it first", settings_json.display()))?,
        None => Value::Object(serde_json::Map::default()),
    };
    if !value.is_object() {
        bail!("{} must hold a JSON object", settings_json.display());
    }
    let mut changes = Vec::new();
    merge(&mut value, template, "", &mut changes);
    if changes.is_empty() {
        return Ok(changes);
    }
    if let Some(text) = &current {
        let backup = backup_path(settings_json);
        fs::write(&backup, text).with_context(|| format!("writing {}", backup.display()))?;
    }
    let text = serde_json::to_string_pretty(&value).context("serializing settings")? + "\n";
    write_atomic(settings_json, &text)?;
    Ok(changes)
}

pub fn backup_path(settings_json: &Path) -> PathBuf {
    let mut name = settings_json.as_os_str().to_owned();
    name.push(BACKUP_SUFFIX);
    PathBuf::from(name)
}

/// Merges `template` into `target`, describing every change at its dotted `path` in `changes`.
fn merge(target: &mut Value, template: &Value, path: &str, changes: &mut Vec<String>) {
    match (target, template) {
        (Value::Object(target), Value::Object(template)) => {
            for (key, value) in template {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                if let Some(existing) = target.get_mut(key) {
                    merge(existing, value, &child, changes);
                } else {
                    changes.push(format!("{child} = {}", short(value)));
                    target.insert(key.clone(), value.clone());
                }
            }
        }
        (Value::Array(target), Value::Array(template)) => {
            let added: Vec<&Value> = template.iter().filter(|item| !target.contains(item)).collect();
            if added.is_empty() {
                return;
            }
            let list: Vec<String> = added.iter().map(|item| short(item)).collect();
            changes.push(format!("{path} + {}", list.join(", ")));
            target.extend(added.into_iter().cloned());
        }
        (target, template) if target != template => {
            changes.push(format!("{path}: {} → {}", short(target), short(template)));
            *target = template.clone();
        }
        _ => {}
    }
}

/// A value as it reads in a notification: strings without quotes, objects as compact JSON.
fn short(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Writes through a temporary file, so a crash never leaves Claude Code half a file.
pub(super) fn write_atomic(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".power-idea.tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pi-fix-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn templates_are_valid() {
        assert!(RULES_TEMPLATE.starts_with(RULES_MARKER));
        let settings: Value = serde_json::from_str(SETTINGS_TEMPLATE).unwrap();
        assert_eq!(settings["sandbox"]["enabled"], Value::Bool(true));
        assert_eq!(
            settings["sandbox"]["allowUnsandboxedCommands"],
            Value::Bool(false)
        );
        assert_eq!(settings["sandbox"]["excludedCommands"][0], "docker");
        let rules = |key: &str| -> Vec<String> {
            settings["permissions"][key]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r.as_str().unwrap().to_owned())
                .collect()
        };
        let (allow, ask) = (rules("allow"), rules("ask"));
        for rule in &allow {
            assert_eq!(
                super::super::settings::classify_allow(rule),
                None,
                "the template's own rule trips the check: {rule}"
            );
            assert!(!ask.contains(rule), "{rule} is both allowed and asked");
        }
        for risky in [
            "Bash(docker run:*)",
            "Bash(docker compose down:*)",
            "Bash(docker system prune:*)",
        ] {
            assert!(ask.contains(&risky.to_owned()), "{risky}");
        }
    }

    #[test]
    fn rules_are_appended_once() {
        let dir = temp("rules");
        let path = dir.join("CLAUDE.md");
        fs::write(&path, "# Mine\nBe brief.").unwrap();
        assert!(add_rules(&path, RULES_TEMPLATE).unwrap());
        assert!(!add_rules(&path, RULES_TEMPLATE).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Mine\nBe brief.\n\n<!-- power-idea:security-rules -->"));
        assert_eq!(text.matches(RULES_MARKER).count(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_templates_win_and_get_the_marker() {
        let dir = temp("tpl");
        assert_eq!(rules_template(&dir), RULES_TEMPLATE);
        fs::write(dir.join(RULES_FILE), "## My rules\n").unwrap();
        assert_eq!(rules_template(&dir), format!("{RULES_MARKER}\n## My rules\n"));
        fs::write(dir.join(SETTINGS_FILE), r#"{"sandbox":{"enabled":true}}"#).unwrap();
        assert_eq!(
            settings_template(&dir).unwrap()["sandbox"]["enabled"],
            Value::Bool(true)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_merge_keeps_user_values_and_order() {
        let dir = temp("settings");
        let path = dir.join("settings.json");
        fs::write(
            &path,
            r#"{"model":"opus","sandbox":{"enabled":false,"excludedCommands":["docker"]},
                "permissions":{"allow":["Bash(cargo test:*)"],"deny":["Read(./.env)"]},"env":{"A":"1"}}"#,
        )
        .unwrap();
        let template: Value = serde_json::from_str(SETTINGS_TEMPLATE).unwrap();
        let changes = harden_settings(&path, &template).unwrap();
        assert!(
            changes.contains(&"sandbox.enabled: false → true".to_string()),
            "{changes:?}"
        );
        assert!(changes.contains(&"sandbox.allowUnsandboxedCommands = false".to_string()));
        assert!(
            changes
                .iter()
                .any(|c| c.starts_with("permissions.deny + Read(./.env.*)")),
            "{changes:?}"
        );
        assert!(
            changes.iter().all(|c| !c.contains("Read(./.env),")),
            "rules already there are not listed: {changes:?}"
        );
        assert!(
            harden_settings(&path, &template).unwrap().is_empty(),
            "a second run changes nothing"
        );

        let text = fs::read_to_string(&path).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["sandbox"]["enabled"], Value::Bool(true));
        assert_eq!(value["sandbox"]["excludedCommands"][0], "docker");
        assert_eq!(value["permissions"]["allow"][0], "Bash(cargo test:*)");
        let deny = value["permissions"]["deny"].as_array().unwrap();
        assert_eq!(deny.iter().filter(|r| *r == "Read(./.env)").count(), 1);
        let keys: Vec<&String> = value.as_object().unwrap().keys().collect();
        assert_eq!(
            keys[..4],
            ["model", "sandbox", "permissions", "env"],
            "user keys keep their order"
        );
        assert!(
            fs::read_to_string(backup_path(&path))
                .unwrap()
                .contains("\"enabled\":false")
        );

        fs::write(&path, "{ broken").unwrap();
        assert!(harden_settings(&path, &template).is_err());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{ broken",
            "an invalid file stays as it is"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
