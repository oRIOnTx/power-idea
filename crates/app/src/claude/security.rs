//! Settings → Claude Code → Security check: every finding of the last check with its file and
//! fix, and the templates the fixes use (the user's own copies in the IDE's Claude folder).

use std::path::Path;

use claude_integration::audit::{Finding, Fix, Item, Severity, fix};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::setting::{SettingGroup, SettingItem};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

use super::folder::tilde;
use crate::style::{dialog_button, signal_dot};
use crate::workspace::{AuditNotify, Workspace, fix_label};

pub(super) fn group(workspace: WeakEntity<Workspace>) -> SettingGroup {
    SettingGroup::new()
        .title("Security check")
        .description(
            "Checks ~/.claude and this project's .claude/, CLAUDE.md and .mcp.json when the project opens: \
             sandbox, permission rules, secrets. Fixes back every file up; project files change only after \
             you confirm. Harden and the rules use the templates below.",
        )
        .item(SettingItem::render(move |_, _, cx| render(&workspace, cx)))
}

fn render(workspace: &WeakEntity<Workspace>, cx: &App) -> AnyElement {
    let findings = workspace
        .upgrade()
        .map_or_default(|ws| ws.read(cx).claude_findings().to_vec());
    let summary = if findings.is_empty() {
        "No findings.".to_string()
    } else {
        format!("{} finding(s).", findings.len())
    };
    v_flex()
        .gap_2()
        .child(actions(workspace).child(div().text_sm().child(summary)))
        .children(
            findings
                .iter()
                .enumerate()
                .map(|(ix, finding)| row(ix, finding, workspace, cx)),
        )
        .into_any_element()
}

fn actions(workspace: &WeakEntity<Workspace>) -> Div {
    let (check, harden, rules) = (workspace.clone(), workspace.clone(), workspace.clone());
    let (rules_tpl, settings_tpl) = (workspace.clone(), workspace.clone());
    h_flex()
        .gap_2()
        .flex_wrap()
        .child(
            dialog_button("audit-check")
                .label("Check again")
                .on_click(move |_, _, cx| {
                    check
                        .update(cx, |ws, cx| ws.check_claude_config(AuditNotify::Report, cx))
                        .ok();
                }),
        )
        .child(
            dialog_button("audit-harden-all")
                .label("Harden settings")
                .on_click(move |_, window, cx| {
                    harden
                        .update(cx, |ws, cx| {
                            ws.request_claude_fix(Fix::HardenSettings, None, window, cx);
                        })
                        .ok();
                }),
        )
        .child(
            dialog_button("audit-rules-all")
                .label("Add security rules")
                .on_click(move |_, window, cx| {
                    rules
                        .update(cx, |ws, cx| {
                            ws.request_claude_fix(Fix::AddRules, None, window, cx);
                        })
                        .ok();
                }),
        )
        .child(
            dialog_button("audit-edit-rules-tpl")
                .label("Edit rules template")
                .on_click(move |_, window, cx| {
                    edit_template(&rules_tpl, fix::RULES_FILE, fix::RULES_TEMPLATE, window, cx);
                }),
        )
        .child(
            dialog_button("audit-edit-settings-tpl")
                .label("Edit settings template")
                .on_click(move |_, window, cx| {
                    edit_template(
                        &settings_tpl,
                        fix::SETTINGS_FILE,
                        fix::SETTINGS_TEMPLATE,
                        window,
                        cx,
                    );
                }),
        )
}

fn row(ix: usize, finding: &Finding, workspace: &WeakEntity<Workspace>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let color = match finding.severity {
        Severity::Critical => theme.danger,
        Severity::Warning => theme.warning,
        Severity::Info => theme.muted_foreground,
    };
    let (open_ws, path) = (workspace.clone(), finding.file.clone());
    let fix_button = finding.fix.map(|fix| {
        let (ws, file) = (workspace.clone(), finding.file.clone());
        dialog_button(("audit-fix", ix))
            .label(fix_label(fix))
            .on_click(move |_, window, cx| {
                let file = Some(file.clone());
                ws.update(cx, |ws, cx| ws.request_claude_fix(fix, file, window, cx))
                    .ok();
            })
    });
    h_flex()
        .gap_2()
        .items_start()
        .child(div().pt_1p5().child(signal_dot(color)))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().child(finding.title.clone()))
                .child(div().text_xs().text_color(theme.muted_foreground).child(format!(
                    "{} — {}",
                    finding.detail,
                    tilde(&finding.file)
                )))
                .children(
                    finding
                        .items
                        .iter()
                        .enumerate()
                        .map(|(item_ix, item)| item_row((ix, item_ix), item, finding, workspace, cx)),
                ),
        )
        .children(fix_button)
        .child(
            dialog_button(("audit-open", ix))
                .label("Open")
                .on_click(move |_, window, cx| open(&open_ws, &path, window, cx)),
        )
        .into_any_element()
}

/// One rule or command of a finding, with its line; a click opens the file there.
fn item_row(
    id: (usize, usize),
    item: &Item,
    finding: &Finding,
    workspace: &WeakEntity<Workspace>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (workspace, path, line) = (workspace.clone(), finding.file.clone(), item.line);
    let id = ElementId::Name(format!("audit-item-{}-{}", id.0, id.1).into());
    h_flex()
        .id(id)
        .mt_1()
        .px_2()
        .py_0p5()
        .gap_2()
        .rounded_sm()
        .bg(theme.secondary)
        .cursor_pointer()
        .hover(|s| s.bg(theme.list_hover))
        .on_click(move |_, window, cx| open_at(&workspace, &path, line, window, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_family(theme.mono_font_family.clone())
                .child(item.text.clone()),
        )
        .children(line.map(|line| {
            div()
                .flex_none()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("line {}", line + 1))
        }))
        .into_any_element()
}

fn open(workspace: &WeakEntity<Workspace>, path: &Path, window: &mut Window, cx: &mut App) {
    open_at(workspace, path, None, window, cx);
}

/// Opens `path`, at the zero-based `line` when there is one.
fn open_at(
    workspace: &WeakEntity<Workspace>,
    path: &Path,
    line: Option<usize>,
    window: &mut Window,
    cx: &mut App,
) {
    if !path.exists() {
        let note = Notification::info(format!("{} does not exist yet.", tilde(path)));
        return window.push_notification(note, cx);
    }
    let position = line.map(|line| (line, 0));
    workspace
        .update(cx, |ws, cx| ws.open_path(path, position, window, cx))
        .ok();
}

/// Opens the user's copy of a template, creating it from the built-in one first.
fn edit_template(
    workspace: &WeakEntity<Workspace>,
    name: &str,
    built_in: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let path = super::state(cx).dir.root.join(name);
    if !path.exists()
        && let Err(err) = std::fs::write(&path, built_in)
    {
        let note = Notification::error(format!("Cannot create {}: {err}", path.display()));
        return window.push_notification(note, cx);
    }
    workspace
        .update(cx, |ws, cx| ws.open_path(&path, None, window, cx))
        .ok();
}
