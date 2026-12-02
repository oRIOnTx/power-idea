//! Hook commands the user has reviewed and trusted, per settings file: the finding about a
//! project's hooks stays hidden until its commands change. Kept in the IDE's Claude folder.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context as _, Result, bail};
use serde_json::Value;

use super::fix::write_atomic;
use super::settings::run_commands;

/// The trust list's name in the IDE's Claude folder.
pub const TRUST_FILE: &str = "trusted-commands.json";

/// Settings file path → the commands it ran when the user trusted it.
pub type Trusted = BTreeMap<String, Vec<String>>;

/// The trust list; empty when there is none or it cannot be read.
pub fn load(trust_file: Option<&Path>) -> Trusted {
    trust_file
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Whether `commands` are exactly what the user trusted for `settings` (in any order).
pub(super) fn is_trusted(trusted: &Trusted, settings: &Path, commands: &[&str]) -> bool {
    let Some(known) = trusted.get(settings.to_string_lossy().as_ref()) else {
        return false;
    };
    let mut known: Vec<&str> = known.iter().map(String::as_str).collect();
    let mut current = commands.to_vec();
    known.sort_unstable();
    current.sort_unstable();
    known == current
}

/// Records the commands `settings` runs now as trusted; returns them.
pub fn trust(trust_file: &Path, settings: &Path) -> Result<Vec<String>> {
    let text = fs::read_to_string(settings).with_context(|| format!("reading {}", settings.display()))?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON; repair it first", settings.display()))?;
    let commands: Vec<String> = run_commands(&value).into_iter().map(String::from).collect();
    if commands.is_empty() {
        bail!("{} runs no commands", settings.display());
    }
    let mut trusted = load(Some(trust_file));
    trusted.insert(settings.to_string_lossy().into_owned(), commands.clone());
    let text = serde_json::to_string_pretty(&trusted).context("serializing the trust list")? + "\n";
    write_atomic(trust_file, &text)?;
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn trust_holds_until_the_commands_change() {
        let dir = std::env::temp_dir().join(format!("pi-trust-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let (list, settings) = (dir.join(TRUST_FILE), dir.join("settings.json"));
        fs::write(
            &settings,
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"a"},{"type":"command","command":"b"}]}]}}"#,
        )
        .unwrap();
        assert_eq!(trust(&list, &settings).unwrap(), ["a", "b"]);
        let trusted = load(Some(&list));
        assert!(is_trusted(&trusted, &settings, &["b", "a"]));
        assert!(!is_trusted(&trusted, &settings, &["a", "b", "c"]));
        assert!(!is_trusted(&trusted, &PathBuf::from("other.json"), &["a", "b"]));

        fs::write(&settings, "{}").unwrap();
        assert!(trust(&list, &settings).is_err(), "nothing to trust");
        let _ = fs::remove_dir_all(&dir);
    }
}
