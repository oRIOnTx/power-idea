//! Fixes for one settings file, in any scope: repairing JSON that Claude Code's own parser would
//! reject, turning off the dangerous switches a file sets and removing risky allow rules. All keep a
//! backup first.

use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use serde_json::Value;

use super::fix::write_atomic;
use super::settings::classify_allow;

/// JSON with comments, trailing commas and a byte-order mark removed, and what was removed.
#[derive(Debug, PartialEq, Eq)]
pub struct Repaired {
    pub text: String,
    pub changes: Vec<String>,
}

/// Repairs the common hand-edit mistakes; `None` when the text is still not JSON after that.
pub fn repair_json(text: &str) -> Option<Repaired> {
    let mut changes = Vec::new();
    let without_bom = text.strip_prefix('\u{feff}');
    if without_bom.is_some() {
        changes.push("Removed the byte-order mark".to_string());
    }
    let (text, comments, commas) = strip(without_bom.unwrap_or(text));
    if comments > 0 {
        changes.push(format!("Removed {comments} comment(s)"));
    }
    if commas > 0 {
        changes.push(format!("Removed {commas} trailing comma(s)"));
    }
    serde_json::from_str::<Value>(&text).ok()?;
    Some(Repaired { text, changes })
}

/// Removes comments and trailing commas outside strings. Returns (text, comments, commas).
fn strip(text: &str) -> (String, usize, usize) {
    let (mut out, mut comments, mut commas) = (String::with_capacity(text.len()), 0, 0);
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    // Where the last comma went in `out`, while only blanks and comments follow it.
    let mut comma_at: Option<usize> = None;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '/' if chars.peek() == Some(&'/') => {
                comments += 1;
                if chars.by_ref().any(|next| next == '\n') {
                    out.push('\n');
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                comments += 1;
                chars.next();
                let mut previous = ' ';
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
            }
            c if c.is_whitespace() => out.push(c),
            ',' => {
                comma_at = Some(out.len());
                out.push(c);
            }
            '}' | ']' => {
                if let Some(at) = comma_at.take() {
                    out.remove(at);
                    commas += 1;
                }
                out.push(c);
            }
            _ => {
                comma_at = None;
                in_string = c == '"';
                out.push(c);
            }
        }
    }
    (out, comments, commas)
}

/// Repairs `path` in place, copying the original to `backup`. Returns what was removed (empty:
/// the file was already valid). Errors name the line and column when the file cannot be repaired.
pub fn repair_settings(path: &Path, backup: &Path) -> Result<Vec<String>> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let Err(err) = serde_json::from_str::<Value>(&text) else {
        return Ok(Vec::new());
    };
    let Some(repaired) = repair_json(&text) else {
        bail!(
            "{} cannot be repaired automatically: {err}. Open it and fix that line by hand.",
            path.display()
        );
    };
    save_backup(backup, &text)?;
    write_atomic(path, &repaired.text)?;
    Ok(repaired.changes)
}

/// Turns on the sandbox and removes the bypass switches that `path` sets, copying the original to
/// `backup`. Returns one line per change (empty: nothing to change, nothing written).
pub fn secure_settings(path: &Path, backup: &Path) -> Result<Vec<String>> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut value: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON; repair it first", path.display()))?;
    let changes = secure(&mut value);
    if changes.is_empty() {
        return Ok(changes);
    }
    save_backup(backup, &text)?;
    let text = serde_json::to_string_pretty(&value).context("serializing settings")? + "\n";
    write_atomic(path, &text)?;
    Ok(changes)
}

/// The edits `secure_settings` makes, on a parsed file.
fn secure(value: &mut Value) -> Vec<String> {
    let mut changes = Vec::new();
    if let Some(enabled) = value.pointer_mut("/sandbox/enabled")
        && *enabled == Value::Bool(false)
    {
        *enabled = Value::Bool(true);
        changes.push("sandbox.enabled: false → true".to_string());
    }
    if let Some(permissions) = value.get_mut("permissions").and_then(Value::as_object_mut)
        && permissions.get("defaultMode").and_then(Value::as_str) == Some("bypassPermissions")
    {
        permissions.remove("defaultMode");
        changes.push("permissions.defaultMode \"bypassPermissions\" removed".to_string());
    }
    let Some(root) = value.as_object_mut() else {
        return changes;
    };
    if root.get("skipDangerousModePermissionPrompt") == Some(&Value::Bool(true)) {
        root.remove("skipDangerousModePermissionPrompt");
        changes.push("skipDangerousModePermissionPrompt removed".to_string());
    }
    if let Some(all) = root.get_mut("enableAllProjectMcpServers")
        && *all == Value::Bool(true)
    {
        *all = Value::Bool(false);
        changes.push("enableAllProjectMcpServers: true → false".to_string());
    }
    changes
}

/// Removes the `permissions.allow` rules the check reports (any command, root, interpreters,
/// network, deletion, push), copying the original to `backup`. Returns one line per removed rule.
pub fn remove_risky_rules(path: &Path, backup: &Path) -> Result<Vec<String>> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut value: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON; repair it first", path.display()))?;
    let changes = remove_risky(&mut value);
    if changes.is_empty() {
        return Ok(changes);
    }
    save_backup(backup, &text)?;
    let text = serde_json::to_string_pretty(&value).context("serializing settings")? + "\n";
    write_atomic(path, &text)?;
    Ok(changes)
}

/// The edits `remove_risky_rules` makes, on a parsed file.
fn remove_risky(value: &mut Value) -> Vec<String> {
    let Some(allow) = value
        .pointer_mut("/permissions/allow")
        .and_then(Value::as_array_mut)
    else {
        return Vec::new();
    };
    let mut changes = Vec::new();
    allow.retain(|rule| {
        let risky = rule.as_str().is_some_and(|r| classify_allow(r).is_some());
        if risky {
            changes.push(format!(
                "Removed allow rule {}",
                rule.as_str().unwrap_or_default()
            ));
        }
        !risky
    });
    changes
}

fn save_backup(backup: &Path, text: &str) -> Result<()> {
    if let Some(dir) = backup.parent() {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    fs::write(backup, text).with_context(|| format!("writing {}", backup.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_comments_and_trailing_commas_but_not_strings() {
        let text = "\u{feff}{\n  // mine\n  \"url\": \"http://x//y\", /* old */\n  \"a\": [1, 2,],\n  \"s\": \"a,}\",\n}\n";
        let repaired = repair_json(text).unwrap();
        let value: Value = serde_json::from_str(&repaired.text).unwrap();
        assert_eq!(value["url"], "http://x//y");
        assert_eq!(value["s"], "a,}");
        assert_eq!(value["a"], serde_json::json!([1, 2]));
        assert_eq!(
            repaired.changes,
            [
                "Removed the byte-order mark",
                "Removed 2 comment(s)",
                "Removed 2 trailing comma(s)"
            ]
        );
    }

    #[test]
    fn unrepairable_text_is_none() {
        assert_eq!(repair_json("{\"a\": 1 \"b\": 2}"), None);
        assert_eq!(repair_json("{ broken"), None);
    }

    #[test]
    fn repair_settings_keeps_a_backup_and_reports_the_line() {
        let dir = std::env::temp_dir().join(format!("pi-repair-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (path, backup) = (dir.join("settings.json"), dir.join("backups/settings.json"));
        fs::write(&path, "{\"a\": 1,}").unwrap();
        assert_eq!(
            repair_settings(&path, &backup).unwrap(),
            ["Removed 1 trailing comma(s)"]
        );
        assert_eq!(fs::read_to_string(&backup).unwrap(), "{\"a\": 1,}");
        assert!(
            repair_settings(&path, &backup).unwrap().is_empty(),
            "already valid"
        );

        fs::write(&path, "{\n\"a\": 1\n\"b\": 2}").unwrap();
        let err = repair_settings(&path, &backup).unwrap_err().to_string();
        assert!(err.contains("line 3"), "{err}");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n\"a\": 1\n\"b\": 2}",
            "left as it was"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn secure_turns_off_dangerous_switches_only() {
        let mut value: Value = serde_json::from_str(
            r#"{"sandbox":{"enabled":false,"excludedCommands":["docker"]},
                "permissions":{"defaultMode":"bypassPermissions","allow":["Bash(cargo test:*)"]},
                "skipDangerousModePermissionPrompt":true,"enableAllProjectMcpServers":true,"model":"opus"}"#,
        )
        .unwrap();
        assert_eq!(secure(&mut value).len(), 4);
        assert_eq!(value["sandbox"]["enabled"], true);
        assert_eq!(value["sandbox"]["excludedCommands"][0], "docker");
        assert!(value["permissions"].get("defaultMode").is_none());
        assert_eq!(value["permissions"]["allow"][0], "Bash(cargo test:*)");
        assert!(value.get("skipDangerousModePermissionPrompt").is_none());
        assert_eq!(value["enableAllProjectMcpServers"], false);
        assert_eq!(value["model"], "opus");
        assert!(secure(&mut value).is_empty(), "a second run changes nothing");
    }

    #[test]
    fn remove_risky_keeps_narrow_rules() {
        let mut value: Value = serde_json::from_str(
            r#"{"permissions":{"allow":["Bash(cargo test:*)","Bash(python3 -c 'x' *)","Bash(*)","WebSearch"]}}"#,
        )
        .unwrap();
        assert_eq!(
            remove_risky(&mut value),
            [
                "Removed allow rule Bash(python3 -c 'x' *)",
                "Removed allow rule Bash(*)"
            ]
        );
        assert_eq!(
            value["permissions"]["allow"],
            serde_json::json!(["Bash(cargo test:*)", "WebSearch"])
        );
        assert!(remove_risky(&mut value).is_empty());
    }
}
