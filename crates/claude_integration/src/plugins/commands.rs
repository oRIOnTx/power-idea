//! `claude plugin` command lines: the text shown and copied (`claude …`), and the script the IDE
//! runs in a terminal tab, built from validated names only.

use std::fmt::Write as _;

use super::catalog::{Entry, Kind};
use crate::launcher::shell_quote;

/// What the card shows and copies.
pub fn install(entry: &Entry) -> Option<String> {
    (entry.kind == Kind::Plugin).then(|| format!("claude plugin install {}@{}", entry.id, entry.marketplace))
}

pub fn uninstall(plugin_id: &str, scope: &str) -> String {
    display(&Step::uninstall(plugin_id, scope).args)
}

pub fn update(plugin_id: &str) -> String {
    format!("claude plugin update {plugin_id}")
}

/// One `claude plugin` call of a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// e.g. "Installing security-guidance".
    pub label: String,
    /// Arguments after `claude`, e.g. `["plugin", "install", "x@m"]`.
    pub args: Vec<String>,
}

impl Step {
    pub fn install(entry: &Entry) -> Option<Self> {
        let id = entry.plugin_id()?;
        Some(Self {
            label: format!("Installing {}", entry.id),
            args: vec!["plugin".into(), "install".into(), id],
        })
    }

    /// `scope` is where it is installed (user, project, local); `claude` defaults to user.
    pub fn uninstall(plugin_id: &str, scope: &str) -> Self {
        let mut args = vec!["plugin".into(), "uninstall".into()];
        if scope != "user" {
            args.extend(["--scope".into(), scope.into()]);
        }
        args.push(plugin_id.into());
        Self {
            label: format!("Uninstalling {plugin_id}"),
            args,
        }
    }

    pub fn update(plugin_id: &str) -> Self {
        Self {
            label: format!("Updating {plugin_id}"),
            args: vec!["plugin".into(), "update".into(), plugin_id.into()],
        }
    }
}

/// A `/bin/sh` command line that runs every step in turn, printing `[i/n]` progress, each failure
/// and a summary; it exits non-zero when any step failed. `/bin/sh` keeps the syntax independent
/// of the user's shell (fish, …).
pub fn script(claude: &str, steps: &[Step]) -> String {
    let total = steps.len();
    let mut body = String::from("failed=0\n");
    for (ix, step) in steps.iter().enumerate() {
        let command = std::iter::once(claude.to_string())
            .chain(step.args.iter().cloned())
            .map(|arg| shell_quote(&arg))
            .collect::<Vec<_>>()
            .join(" ");
        let header = format!(
            "\n▶ [{}/{total}] {}…\n$ {}\n",
            ix + 1,
            step.label,
            display(&step.args)
        );
        let failure = format!("✗ {} failed\n", step.label);
        // Writing to a String cannot fail.
        let _ = writeln!(
            body,
            "printf '%s' {}\n{command} || {{ failed=$((failed+1)); printf '%s' {}; }}",
            shell_quote(&header),
            shell_quote(&failure),
        );
    }
    let _ = write!(
        body,
        "if [ \"$failed\" -eq 0 ]; then printf '\\n✓ Done: {total} of {total}.\\n'; \
         else printf '\\n%s of {total} failed. Details above; also in the IDE error journal.\\n' \"$failed\"; fi\n\
         [ \"$failed\" -eq 0 ]\n"
    );
    format!("/bin/sh -c {}", shell_quote(&body))
}

/// The step as the user would type it.
fn display(args: &[String]) -> String {
    std::iter::once("claude".to_string())
        .chain(args.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use crate::plugins::Catalog;

    #[test]
    fn shown_commands() {
        let catalog = Catalog::bundled().unwrap();
        let entry = catalog.get("code-review").unwrap();
        assert_eq!(
            install(entry).as_deref(),
            Some("claude plugin install code-review@claude-plugins-official")
        );
        assert_eq!(
            install(catalog.get("bug-hunting").unwrap()),
            None,
            "guides install nothing"
        );
        assert_eq!(uninstall("x@m", "user"), "claude plugin uninstall x@m");
        assert_eq!(
            uninstall("x@m", "project"),
            "claude plugin uninstall --scope project x@m"
        );
    }

    /// The script really runs: a fake `claude` that fails for one plugin.
    #[test]
    fn script_reports_progress_and_failures() {
        let dir = std::env::temp_dir().join(format!("pi-plugins-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("fake claude");
        std::fs::write(&fake, "#!/bin/sh\necho \"called: $*\"\n[ \"$3\" != \"bad@m\" ]\n").unwrap();
        Command::new("chmod").arg("+x").arg(&fake).status().unwrap();
        let steps = [
            Step::uninstall("good@m", "user"),
            Step::uninstall("bad@m", "user"),
            Step::update("it's@m"),
        ];
        let line = script(fake.to_str().unwrap(), &steps);
        let out = Command::new("/bin/sh").arg("-c").arg(&line).output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(!out.status.success());
        assert!(
            stdout.contains("▶ [1/3] Uninstalling good@m…\n$ claude plugin uninstall good@m"),
            "{stdout}"
        );
        assert!(
            stdout.contains("called: plugin uninstall bad@m\n✗ Uninstalling bad@m failed"),
            "{stdout}"
        );
        assert!(
            stdout.contains("called: plugin update it's@m"),
            "quoting survives: {stdout}"
        );
        assert!(stdout.contains("1 of 3 failed"), "{stdout}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
