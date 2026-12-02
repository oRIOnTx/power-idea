//! Security check of Claude Code's configuration for this project: runs on open and on request,
//! raises one notification for warnings, and applies the fixes the user clicks.

use claude_integration::audit::{self, Finding, Fix, Severity, Sources};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::{Notification, NotificationType};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use super::{Notice, Workspace};

mod fix;

pub use fix::fix_label;

/// What a check shows once it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditNotify {
    /// The warnings, if any (on project open).
    Warnings,
    /// What changed since the last check, and the warnings (Check again).
    Report,
}

/// Titles listed in the notification; the rest are on the settings page.
const SHOWN: usize = 4;

impl Workspace {
    pub fn claude_findings(&self) -> &[Finding] {
        &self.claude_findings
    }

    /// Re-reads Claude Code's files; `notify` says what the notification shows afterwards.
    pub fn check_claude_config(&mut self, notify: AuditNotify, cx: &mut Context<Self>) {
        let Some(claude_home) = crate::claude::claude_home() else {
            return;
        };
        let sources = Sources {
            claude_home,
            project: Some(self.root.clone()),
            trust_file: trust_file(),
        };
        cx.spawn(async move |this, cx| {
            let findings = cx.background_spawn(async move { audit::run(&sources) }).await;
            this.update(cx, |ws, cx| {
                let summary = match notify {
                    AuditNotify::Warnings => Vec::new(),
                    AuditNotify::Report => check_summary(&ws.claude_findings, &findings),
                };
                let notification = ws.audit_notification(&findings, summary, cx).map(Box::new);
                ws.pending_notices.push(Notice::ClaudeAudit(notification));
                ws.claude_findings = findings;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The warnings, with `summary` (what changed since the last check) on top. `None` when there
    /// is nothing to say.
    fn audit_notification(
        &self,
        findings: &[Finding],
        summary: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Option<Notification> {
        let notable: Vec<Finding> = audit::notable(findings).cloned().collect();
        let (kind, title) = match notable.first() {
            None if summary.is_empty() => return None,
            None => (
                NotificationType::Success,
                "Claude Code: no security warnings".to_string(),
            ),
            Some(first) => (
                if first.severity == Severity::Critical {
                    NotificationType::Error
                } else {
                    NotificationType::Warning
                },
                match notable.len() {
                    1 => "Claude Code: 1 security issue".to_string(),
                    n => format!("Claude Code: {n} security issues"),
                },
            ),
        };
        let workspace = cx.entity().downgrade();
        let notification = Notification::new()
            .with_type(kind)
            .title(title)
            .autohide(notable.is_empty());
        Some(notification.content(move |_, _, cx| notice_body(&notable, &summary, &workspace, cx)))
    }
}

/// What changed between two checks, one line each; says so when nothing did.
fn check_summary(before: &[Finding], after: &[Finding]) -> Vec<String> {
    let key = |f: &Finding| (f.title.clone(), f.file.clone());
    let contains = |list: &[Finding], f: &Finding| list.iter().any(|g| key(g) == key(f));
    let mut lines: Vec<String> = before
        .iter()
        .filter(|f| !contains(after, f))
        .map(|f| format!("Resolved: {}", f.title))
        .collect();
    lines.extend(
        after
            .iter()
            .filter(|f| !contains(before, f))
            .map(|f| format!("New: {}", f.title)),
    );
    if lines.is_empty() {
        lines.push(format!(
            "Checked again: nothing changed ({} finding(s), see Details).",
            after.len()
        ));
    }
    lines
}

fn notice_body(
    findings: &[Finding],
    summary: &[String],
    workspace: &WeakEntity<Workspace>,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let more = findings.len().saturating_sub(SHOWN);
    let has = |fix| findings.iter().any(|f| f.fix == Some(fix));
    let mut buttons = h_flex().gap_2().flex_wrap();
    for (id, fix) in [
        ("audit-harden", Fix::HardenSettings),
        ("audit-rules", Fix::AddRules),
        ("audit-repair", Fix::RepairJson),
        ("audit-secure", Fix::SecureFile),
        ("audit-remove-rules", Fix::RemoveRules),
    ] {
        if has(fix) {
            buttons = buttons.child(fix_button(id, fix, workspace));
        }
    }
    buttons = buttons.child(details_button(workspace));
    v_flex()
        .gap_2()
        .children((!summary.is_empty()).then(|| {
            v_flex()
                .gap_1()
                .text_xs()
                .text_color(muted)
                .children(summary.iter().map(|line| div().child(line.clone())))
        }))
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
                .child("Every file is backed up first; project files are changed only after you confirm."),
        )
        .into_any_element()
}

/// The list of reviewed hook commands in the IDE's Claude folder.
fn trust_file() -> Option<std::path::PathBuf> {
    crate::claude::claude_dir().map(|dir| dir.root.join(audit::trust::TRUST_FILE))
}

/// Opens Settings → Claude Code → Security check.
pub(super) fn details_button(workspace: &WeakEntity<Workspace>) -> Button {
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

fn fix_button(id: &'static str, fix: Fix, workspace: &WeakEntity<Workspace>) -> Button {
    let workspace = workspace.clone();
    Button::new(id)
        .small()
        .primary()
        .label(fix_label(fix))
        .on_click(move |_, window, cx| {
            workspace
                .update(cx, |ws, cx| ws.request_claude_fix(fix, None, window, cx))
                .ok();
        })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use claude_integration::audit::{Finding, Severity};

    use super::check_summary;

    fn finding(title: &str) -> Finding {
        Finding {
            severity: Severity::Warning,
            file: Path::new("/u/.claude/settings.json").to_path_buf(),
            title: title.into(),
            detail: String::new(),
            items: Vec::new(),
            fix: None,
        }
    }

    #[test]
    fn summary_lists_resolved_and_new_findings() {
        let (a, b, c) = (finding("A"), finding("B"), finding("C"));
        assert_eq!(
            check_summary(&[a.clone(), b.clone()], &[b.clone(), c]),
            ["Resolved: A", "New: C"]
        );
        assert_eq!(
            check_summary(std::slice::from_ref(&a), std::slice::from_ref(&a)),
            ["Checked again: nothing changed (1 finding(s), see Details)."]
        );
    }
}
