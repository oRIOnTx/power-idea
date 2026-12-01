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

    /// Writes the fix into `~/.claude`, reports it and checks again.
    pub fn apply_claude_fix(&mut self, fix: Fix, cx: &mut Context<Self>) {
        let (Some(home), Some(ide_dir)) = (crate::claude::claude_home(), crate::claude::claude_dir()) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { apply(fix, &home, &ide_dir.root) })
                .await;
            this.update(cx, |ws, cx| {
                let notice = match result {
                    Ok(message) => Notice::Plain(Box::new(
                        Notification::success(message).title("Claude Code settings updated"),
                    )),
                    Err(err) => Notice::Error(format!("{err:#}")),
                };
                ws.pending_notices.push(notice);
                ws.check_claude_config(true, cx);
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
    let details = workspace.clone();
    buttons = buttons.child(Button::new("audit-details").small().label("Details").on_click(
        move |_, window, cx| {
            details
                .update(cx, |ws, cx| {
                    ws.open_settings_at(crate::settings::SettingsSection::ClaudeSecurity, window, cx);
                })
                .ok();
        },
    ));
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

/// Runs off the UI thread; returns what changed, for the notification.
fn apply(fix: Fix, home: &std::path::Path, ide_dir: &std::path::Path) -> Result<String> {
    use claude_integration::{audit::fix, home as files};
    match fix {
        Fix::AddRules => {
            let path = files::global_rules(home);
            Ok(if fix::add_rules(&path, &fix::rules_template(ide_dir))? {
                format!("Security rules added to {}.", path.display())
            } else {
                "The security rules are already in CLAUDE.md.".into()
            })
        }
        Fix::HardenSettings => {
            let path = files::user_settings(home);
            Ok(
                if fix::harden_settings(&path, &fix::settings_template(ide_dir)?)? {
                    format!(
                        "Sandbox and deny rules merged into {}. Backup: {}. Restart claude sessions to apply.",
                        path.display(),
                        fix::backup_path(&path).display()
                    )
                } else {
                    "settings.json already has everything from the template.".into()
                },
            )
        }
    }
}
