//! Confirmations before anything is installed or removed: third-party installs, uninstall and the
//! Starter pack (which lists the exact commands first). Nothing is installed without a click.

use std::path::Path;

use claude_integration::plugins::commands::{self, Step};
use claude_integration::plugins::{Entry, Status, filter};
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

use super::state;
use crate::style::{confirm_buttons, danger_confirm, lucide};
use crate::workspace::Workspace;

fn run(
    workspace: &WeakEntity<Workspace>,
    title: &str,
    steps: Vec<Step>,
    ids: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) {
    workspace
        .update(cx, |ws, cx| ws.run_plugin_steps(title, &steps, ids, window, cx))
        .ok();
}

/// Official plugins install right away (in a visible tab); others are confirmed first.
pub(super) fn install(workspace: &WeakEntity<Workspace>, entry: &Entry, window: &mut Window, cx: &mut App) {
    let (Some(step), Some(id)) = (Step::install(entry), entry.plugin_id()) else {
        return;
    };
    let title = format!("install {}", entry.id);
    if !entry.source.needs_review() {
        return run(workspace, &title, vec![step], vec![id], window, cx);
    }
    let (workspace, entry) = (workspace.clone(), entry.clone());
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let (workspace, step, id, title) = (workspace.clone(), step.clone(), id.clone(), title.clone());
        dialog
            .confirm()
            .width(px(480.))
            .icon(lucide("triangle-alert").text_color(cx.theme().warning))
            .title(format!("Install {} ({})?", entry.name, entry.source.label()))
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        "This plugin is not written by Anthropic. Plugins can run hooks and MCP servers with your \
                         permissions. Review its source before installing.",
                    )
                    .child(link_row(&entry.homepage_url, cx))
                    .child(command_line(&commands::install(&entry).unwrap_or_default(), cx)),
            )
            .footer(confirm_buttons("Install", ButtonVariant::Primary))
            .on_ok(move |_, window, cx| {
                run(&workspace, &title, vec![step.clone()], vec![id.clone()], window, cx);
                true
            })
    });
}

pub(super) fn update(workspace: &WeakEntity<Workspace>, plugin_id: &str, window: &mut Window, cx: &mut App) {
    let title = format!("update {plugin_id}");
    run(
        workspace,
        &title,
        vec![Step::update(plugin_id)],
        vec![plugin_id.to_string()],
        window,
        cx,
    );
}

pub(super) fn uninstall(
    workspace: &WeakEntity<Workspace>,
    plugin_id: &str,
    scope: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let (workspace, plugin_id, scope) = (workspace.clone(), plugin_id.to_string(), scope.to_string());
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let (workspace, plugin_id, scope) = (workspace.clone(), plugin_id.clone(), scope.clone());
        danger_confirm(dialog, "trash", "Uninstall", cx)
            .title(format!("Uninstall {plugin_id}?"))
            .child(
                v_flex()
                    .gap_2()
                    .child(format!(
                        "Claude Code removes the plugin ({scope} scope). Running Claude sessions keep it until they restart."
                    ))
                    .child(command_line(&commands::uninstall(&plugin_id, &scope), cx)),
            )
            .on_ok(move |_, window, cx| {
                let title = format!("uninstall {plugin_id}");
                run(&workspace, &title, vec![Step::uninstall(&plugin_id, &scope)], vec![plugin_id.clone()], window, cx);
                true
            })
    });
}

/// Lists the essentials not yet installed with their commands, then runs them in one tab.
pub(super) fn starter_pack(
    workspace: &WeakEntity<Workspace>,
    root: &Path,
    window: &mut Window,
    cx: &mut App,
) {
    let Ok(catalog) = state(cx).catalog.clone() else {
        return;
    };
    if state(cx).snapshot.is_none() {
        let note = Notification::info("Still detecting installed plugins; try again in a moment.");
        return window.push_notification(note, cx);
    }
    let missing: Vec<Entry> = filter::starter(&catalog)
        .into_iter()
        .filter(|e| super::status_of(e, root, cx).is_some_and(|s| s == Status::NotInstalled))
        .cloned()
        .collect();
    if missing.is_empty() {
        let note = Notification::success("Every Starter pack plugin is already installed.");
        return window.push_notification(note, cx);
    }
    let workspace = workspace.clone();
    window.open_alert_dialog(cx, move |dialog, _, cx| {
        let (workspace, missing) = (workspace.clone(), missing.clone());
        let rows = missing.iter().map(|entry| {
            v_flex()
                .gap_0p5()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(entry.name.clone()))
                .child(command_line(&commands::install(entry).unwrap_or_default(), cx))
        });
        dialog
            .confirm()
            .width(px(520.))
            .icon(lucide("rocket").text_color(cx.theme().primary))
            .title(format!("Install the Starter pack ({} plugins)?", missing.len()))
            .child(
                v_flex()
                    .gap_3()
                    .child("These commands run one by one in a terminal tab, with progress and errors shown there:")
                    .children(rows),
            )
            .footer(confirm_buttons("Install all", ButtonVariant::Primary))
            .on_ok(move |_, window, cx| {
                let steps: Vec<Step> = missing.iter().filter_map(Step::install).collect();
                let ids: Vec<String> = missing.iter().filter_map(Entry::plugin_id).collect();
                run(&workspace, "Starter pack", steps, ids, window, cx);
                true
            })
    });
}

fn command_line(command: &str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(theme.muted)
        .text_xs()
        .font_family(theme.mono_font_family.clone())
        .child(command.to_string())
}

fn link_row(url: &str, cx: &App) -> Div {
    h_flex()
        .gap_1()
        .text_xs()
        .text_color(cx.theme().link)
        .child(lucide("external-link").xsmall())
        .child(url.to_string())
}
