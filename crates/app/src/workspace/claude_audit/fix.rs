//! Applying the security check's fixes: asks before writing project files, backs every file up,
//! and reports what changed together with what the check still finds.

use std::path::{Path, PathBuf};

use claude_integration::audit::{self, Fix, Sources, fix, repair, trust};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

use super::{details_button, trust_file};
use crate::claude::folder::tilde;
use crate::workspace::{Notice, Workspace};

/// Lines listed before "…and N more".
const CHANGES_SHOWN: usize = 8;

impl Workspace {
    /// Applies `fix` to `file`, or to the file of every finding it fixes. Asks first when that
    /// writes files outside `~/.claude` (the project's own, often committed, settings).
    pub fn request_claude_fix(
        &mut self,
        fix: Fix,
        file: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(home) = crate::claude::claude_home() else {
            return;
        };
        let files = match (fix, file) {
            (Fix::AddRules | Fix::HardenSettings, _) => Vec::new(),
            (_, Some(file)) => vec![file],
            (_, None) => {
                let mut files: Vec<PathBuf> = self
                    .claude_findings
                    .iter()
                    .filter(|f| f.fix == Some(fix))
                    .map(|f| f.file.clone())
                    .collect();
                files.dedup();
                files
            }
        };
        let writes_files = fix != Fix::TrustCommands;
        let outside: Vec<String> = files
            .iter()
            .filter(|_| writes_files)
            .filter(|f| !f.starts_with(&home))
            .map(|f| tilde(f))
            .collect();
        if outside.is_empty() {
            return self.apply_claude_fix(fix, files, cx);
        }
        let workspace = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let (workspace, files) = (workspace.clone(), files.clone());
            crate::style::danger_confirm(dialog, "shield-alert", "Change", cx)
                .title(format!("{}: change project settings?", fix_label(fix)))
                .child(
                    v_flex()
                        .gap_1()
                        .children(
                            outside
                                .iter()
                                .map(|file| div().text_sm().child(format!("• {file}"))),
                        )
                        .child(div().text_sm().child(
                            "A backup goes to the IDE's Claude folder. .claude/settings.json is committed: \
                             review the diff before you commit it.",
                        )),
                )
                .on_ok(move |_, _, cx| {
                    let files = files.clone();
                    workspace
                        .update(cx, |ws, cx| ws.apply_claude_fix(fix, files, cx))
                        .ok();
                    true
                })
        });
    }

    /// Writes the fix, then reports what changed and what the check still finds, in one
    /// notification that replaces the check's own, so the two never disagree.
    fn apply_claude_fix(&mut self, fix: Fix, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let (Some(home), Some(ide_dir)) = (crate::claude::claude_home(), crate::claude::claude_dir()) else {
            return;
        };
        let sources = Sources {
            claude_home: home.clone(),
            project: Some(self.root.clone()),
            trust_file: trust_file(),
        };
        let shown = self.shown_items(fix, &files);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let applied = apply(fix, &files, &shown, &home, &ide_dir.root);
                    (applied, audit::run(&sources))
                })
                .await;
            this.update(cx, |ws, cx| {
                let (applied, findings) = result;
                let remaining = audit::notable(&findings).map(|f| f.title.clone()).collect();
                let notification = match applied {
                    Ok(applied) => fix_notification(applied, remaining, cx.entity().downgrade()),
                    Err(err) => Notification::error(format!("{err:#}"))
                        .title(format!("{} failed", fix_label(fix)))
                        .autohide(false),
                };
                ws.pending_notices
                    .push(Notice::ClaudeAudit(Some(Box::new(notification))));
                ws.claude_findings = findings;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Workspace {
    /// The items each file's finding showed for `fix`, in `files` order: what the user reviewed.
    fn shown_items(&self, fix: Fix, files: &[PathBuf]) -> Vec<Vec<String>> {
        files
            .iter()
            .map(|file| {
                self.claude_findings
                    .iter()
                    .filter(|f| f.fix == Some(fix) && &f.file == file)
                    .flat_map(|f| f.items.iter().map(|item| item.text.clone()))
                    .collect()
            })
            .collect()
    }
}

/// The button text for a fix.
pub fn fix_label(fix: Fix) -> &'static str {
    match fix {
        Fix::HardenSettings => "Harden settings",
        Fix::AddRules => "Add security rules",
        Fix::RepairJson => "Repair JSON",
        Fix::SecureFile => "Secure",
        Fix::RemoveRules => "Remove rules",
        Fix::TrustCommands => "Trust",
    }
}

/// What a fix did, for the notification.
struct Applied {
    /// The file(s) written, or that already had everything.
    file: String,
    /// One line per change; empty when nothing needed changing.
    changes: Vec<String>,
    /// Shown under the changes, e.g. where the backup is.
    note: Option<String>,
}

/// `remaining`: titles of the warnings the check still reports after the fix.
fn fix_notification(
    applied: Applied,
    remaining: Vec<String>,
    workspace: WeakEntity<Workspace>,
) -> Notification {
    let changed = !applied.changes.is_empty();
    let (kind, title) = match (changed, remaining.is_empty()) {
        (true, _) => (NotificationType::Success, format!("Updated {}", applied.file)),
        (false, true) => (
            NotificationType::Info,
            format!("{} is already up to date", applied.file),
        ),
        (false, false) => (
            NotificationType::Warning,
            format!("Nothing to change in {}", applied.file),
        ),
    };
    let notification = Notification::new().with_type(kind).title(title).autohide(false);
    notification.content(move |_, _, cx| fix_body(&applied, &remaining, &workspace, cx))
}

fn fix_body(
    applied: &Applied,
    remaining: &[String],
    workspace: &WeakEntity<Workspace>,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let more = applied.changes.len().saturating_sub(CHANGES_SHOWN);
    let still =
        (!remaining.is_empty()).then(|| {
            v_flex()
                .gap_1()
                .child(div().text_xs().text_color(muted).child(
                    "Still reported: other fixes or a manual edit. Details shows each file and its fix.",
                ))
                .children(
                    remaining
                        .iter()
                        .map(|title| div().text_sm().child(format!("• {title}"))),
                )
                .child(h_flex().child(details_button(workspace)))
        });
    v_flex()
        .gap_2()
        .child(
            v_flex().gap_1().text_sm().children(
                applied
                    .changes
                    .iter()
                    .take(CHANGES_SHOWN)
                    .map(|change| div().child(format!("• {change}"))),
            ),
        )
        .children((more > 0).then(|| {
            div()
                .text_xs()
                .text_color(muted)
                .child(format!("…and {more} more."))
        }))
        .children(
            applied
                .note
                .clone()
                .map(|note| div().text_xs().text_color(muted).child(note)),
        )
        .children(still)
        .into_any_element()
}

/// Runs off the UI thread. `shown`: the items the user saw for each of `files`.
fn apply(fix: Fix, files: &[PathBuf], shown: &[Vec<String>], home: &Path, ide_dir: &Path) -> Result<Applied> {
    use claude_integration::home as user_files;
    match fix {
        Fix::AddRules => {
            let path = user_files::global_rules(home);
            let added = fix::add_rules(&path, &fix::rules_template(ide_dir))?;
            Ok(Applied {
                file: tilde(&path),
                changes: if added {
                    vec!["Security rules appended at the end of the file".into()]
                } else {
                    Vec::new()
                },
                note: None,
            })
        }
        Fix::HardenSettings => {
            let path = user_files::user_settings(home);
            let changes = fix::harden_settings(&path, &fix::settings_template(ide_dir)?)?;
            let note = (!changes.is_empty()).then(|| {
                format!(
                    "Backup: {}. Restart running claude sessions to apply.",
                    tilde(&fix::backup_path(&path))
                )
            });
            Ok(Applied {
                file: tilde(&path),
                changes,
                note,
            })
        }
        Fix::TrustCommands => {
            let list = ide_dir.join(trust::TRUST_FILE);
            let mut changes = Vec::new();
            for (path, shown) in files.iter().zip(shown) {
                let commands = trust::trust(&list, path, shown)?;
                changes.push(format!(
                    "Trusted {} command(s) of {}; you are told again when they change",
                    commands.len(),
                    tilde(path)
                ));
            }
            Ok(Applied {
                file: tilde(&list),
                changes,
                note: None,
            })
        }
        Fix::RepairJson | Fix::SecureFile | Fix::RemoveRules => {
            let mut changes = Vec::new();
            let mut backups = Vec::new();
            for path in files {
                let backup = backup_path(path, home, ide_dir);
                let changed = match fix {
                    Fix::RepairJson => repair::repair_settings(path, &backup)?,
                    Fix::RemoveRules => repair::remove_risky_rules(path, &backup)?,
                    _ => repair::secure_settings(path, &backup)?,
                };
                if changed.is_empty() {
                    continue;
                }
                let prefix = if files.len() > 1 {
                    format!("{}: ", tilde(path))
                } else {
                    String::new()
                };
                changes.extend(changed.into_iter().map(|c| format!("{prefix}{c}")));
                backups.push(tilde(&backup));
            }
            let file = match files {
                [one] => tilde(one),
                many => format!("{} settings files", many.len()),
            };
            let note = (!backups.is_empty()).then(|| {
                format!(
                    "Backup: {}. Restart running claude sessions to apply.",
                    backups.join(", ")
                )
            });
            Ok(Applied { file, changes, note })
        }
    }
}

/// Next to the file in `~/.claude`; in the IDE's Claude folder for a project file, so the backup
/// never lands in the repository.
fn backup_path(path: &Path, home: &Path, ide_dir: &Path) -> PathBuf {
    if path.starts_with(home) {
        return fix::backup_path(path);
    }
    let name: Vec<String> = path
        .components()
        .rev()
        .take(3)
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    ide_dir.join("backups").join(format!("{}.bak", name.join("_")))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::backup_path;

    #[test]
    fn project_backups_stay_out_of_the_repository() {
        let (home, ide) = (Path::new("/u/.claude"), Path::new("/cfg/claude"));
        assert_eq!(
            backup_path(Path::new("/u/.claude/settings.json"), home, ide),
            PathBuf::from("/u/.claude/settings.json.power-idea.bak")
        );
        assert_eq!(
            backup_path(Path::new("/code/app/.claude/settings.local.json"), home, ide),
            PathBuf::from("/cfg/claude/backups/app_.claude_settings.local.json.bak")
        );
    }
}
