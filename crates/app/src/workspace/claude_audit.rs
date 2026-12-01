//! Security check of Claude Code's configuration for this project: runs on open and on request,
//! raises one notification for warnings, and applies the fixes the user clicks.

use claude_integration::audit::{self, Finding, Fix, Severity, Sources};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use super::{Notice, Workspace};

/// Titles listed in the notification; the rest are on the settings page.
const SHOWN: usize = 4;

impl Workspace {
    pub fn claude_findings(&self) -> &[Finding] {
        &self.claude_findings
    }

    /// Re-reads Claude Code's files; `notify` raises (or replaces, or removes) the notification.
    pub fn check_claude_config(&mut self, notify: bool, cx: &mut Context<Self>) {
        let Some(claude_home) = crate::claude::claude_home() else {
            return;
        };
        let sources = Sources {
            claude_home,
            project: Some(self.root.clone()),
        };
        cx.spawn(async move |this, cx| {
            let findings = cx.background_spawn(async move { audit::run(&sources) }).await;
            this.update(cx, |ws, cx| {
                if notify {
                    let notification = ws.audit_notification(&findings, cx).map(Box::new);
                    ws.pending_notices.push(Notice::ClaudeAudit(notification));
                }
                ws.claude_findings = findings;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Writes the fix into `~/.claude`, reports what changed and what the check still finds.
    pub fn apply_claude_fix(&mut self, fix: Fix, cx: &mut Context<Self>) {
        let (Some(home), Some(ide_dir)) = (crate::claude::claude_home(), crate::claude::claude_dir()) else {
            return;
        };
        let sources = Sources {
            claude_home: home.clone(),
            project: Some(self.root.clone()),
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let applied = apply(fix, &home, &ide_dir.root)?;
                    anyhow::Ok((applied, audit::run(&sources)))
                })
                .await;
            this.update(cx, |ws, cx| {
                match result {
                    // One notification: it replaces the check's own, so the two never disagree.
                    Ok((applied, findings)) => {
                        let remaining = audit::notable(&findings).map(|f| f.title.clone()).collect();
                        let workspace = cx.entity().downgrade();
                        let notification = fix_notification(applied, remaining, workspace);
                        ws.pending_notices
                            .push(Notice::ClaudeAudit(Some(Box::new(notification))));
                        ws.claude_findings = findings;
                    }
                    Err(err) => {
                        ws.pending_notices.push(Notice::Error(format!("{err:#}")));
                        ws.check_claude_config(false, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn audit_notification(&self, findings: &[Finding], cx: &mut Context<Self>) -> Option<Notification> {
        let notable: Vec<Finding> = audit::notable(findings).cloned().collect();
        let first = notable.first()?;
        let kind = if first.severity == Severity::Critical {
            NotificationType::Error
        } else {
            NotificationType::Warning
        };
        let title = match notable.len() {
            1 => "Claude Code: 1 security issue".to_string(),
            n => format!("Claude Code: {n} security issues"),
        };
        let workspace = cx.entity().downgrade();
        let notification = Notification::new().with_type(kind).title(title).autohide(false);
        Some(notification.content(move |_, _, cx| notice_body(&notable, &workspace, cx)))
    }
}

fn notice_body(findings: &[Finding], workspace: &WeakEntity<Workspace>, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let more = findings.len().saturating_sub(SHOWN);
    let has = |fix| findings.iter().any(|f| f.fix == Some(fix));
    let mut buttons = h_flex().gap_2().flex_wrap();
    if has(Fix::HardenSettings) {
        buttons = buttons.child(fix_button(
            "audit-harden",
            "Harden settings",
            Fix::HardenSettings,
            workspace,
        ));
    }
    if has(Fix::AddRules) {
        buttons = buttons.child(fix_button(
            "audit-rules",
            "Add security rules",
            Fix::AddRules,
            workspace,
        ));
    }
    buttons = buttons.child(details_button(workspace));
    v_flex()
        .gap_2()
        .child(
            v_flex().gap_1().text_sm().children(
                findings
                    .iter()
                    .take(SHOWN)
                    .map(|f| div().child(format!("• {}", f.title))),
            ),
        )
        .children((more > 0).then(|| {
            div()
                .text_xs()
                .text_color(muted)
                .child(format!("…and {more} more in Settings → Claude Code."))
        }))
        .child(buttons)
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child("Fixes change only ~/.claude; settings.json is backed up first."),
        )
        .into_any_element()
}

/// Opens Settings → Claude Code → Security check.
fn details_button(workspace: &WeakEntity<Workspace>) -> Button {
    let workspace = workspace.clone();
    Button::new("audit-details")
        .small()
        .label("Details")
        .on_click(move |_, window, cx| {
            workspace
                .update(cx, |ws, cx| {
                    ws.open_settings_at(crate::settings::SettingsSection::ClaudeSecurity, window, cx);
                })
                .ok();
        })
}

fn fix_button(id: &'static str, label: &'static str, fix: Fix, workspace: &WeakEntity<Workspace>) -> Button {
    let workspace = workspace.clone();
    Button::new(id)
        .small()
        .primary()
        .label(label)
        .on_click(move |_, _, cx| {
            workspace.update(cx, |ws, cx| ws.apply_claude_fix(fix, cx)).ok();
        })
}

/// What a fix did, for the notification.
struct Applied {
    /// The file written (or that already had everything).
    file: String,
    /// One line per change; empty when the file already had everything.
    changes: Vec<String>,
    /// Shown under the changes, e.g. where the backup is.
    note: Option<String>,
}

/// Lines listed before "…and N more".
const CHANGES_SHOWN: usize = 8;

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
    let still = (!remaining.is_empty()).then(|| {
        v_flex()
            .gap_1()
            .child(div().text_xs().text_color(muted).child(
                "Still reported: this fix cannot change these (project files or manual edits). \
                 Details shows each file.",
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

/// Runs off the UI thread.
fn apply(fix: Fix, home: &std::path::Path, ide_dir: &std::path::Path) -> Result<Applied> {
    use claude_integration::{audit::fix, home as files};
    let tilde = |path: &std::path::Path| crate::claude::folder::tilde(path);
    match fix {
        Fix::AddRules => {
            let path = files::global_rules(home);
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
            let path = files::user_settings(home);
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
    }
}
