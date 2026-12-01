//! Offers to add big untracked folders (caches, dependencies, uploads) to
//! `.gitignore` with one click: once as a notification, and as a banner in
//! the Commit tool window while they stay untracked.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;
use vcs::IgnoreHint;

use super::Workspace;
use super::git::GitState;

impl Workspace {
    /// Shows a notification for each hint folder not offered yet in this window.
    pub(super) fn offer_ignore_hints(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(git) = self.git.as_mut() else { return };
        let new: Vec<IgnoreHint> = git
            .ignore_hints
            .iter()
            .filter(|h| git.offered_hints.insert(h.dir.clone()))
            .cloned()
            .collect();
        for hint in new {
            let notification = self.ignore_hint_notification(hint, cx);
            window.push_notification(notification, cx);
        }
    }

    fn ignore_hint_notification(&self, hint: IgnoreHint, cx: &mut Context<Self>) -> Notification {
        let workspace = cx.entity().downgrade();
        let title = format!("{}/ has {} untracked files", hint.dir, hint.files);
        Notification::warning("")
            .title(title)
            .autohide(false)
            .content(move |_, _, cx| {
                let (workspace, hint) = (workspace.clone(), hint.clone());
                let notification = cx.entity().downgrade();
                v_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .child("Looks like a cache, dependencies or uploads. Ignoring it keeps git and the IDE fast."),
                    )
                    .child(
                        h_flex().child(
                            Button::new("ignore-hint")
                                .small()
                                .primary()
                                .label(format!("Add {} to .gitignore", hint.rule()))
                                .on_click(move |_, window, cx| {
                                    workspace
                                        .update(cx, |ws, cx| ws.add_to_gitignore(&hint, window, cx))
                                        .ok();
                                    notification.update(cx, |n, cx| n.dismiss(window, cx)).ok();
                                }),
                        ),
                    )
                    .into_any_element()
            })
    }

    /// Appends the hint's rule to the repository's root `.gitignore`.
    pub(super) fn add_to_gitignore(
        &mut self,
        hint: &IgnoreHint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(git) = self.git.as_ref() else { return };
        let path = git.repo.root().join(".gitignore");
        let rule = hint.rule();
        let label = rule.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let existing = match std::fs::read_to_string(&path) {
                        Ok(text) => text,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
                        Err(err) => return Err(err),
                    };
                    let Some(text) = vcs::append_ignore_rule(&existing, &rule) else {
                        return Ok(false);
                    };
                    std::fs::write(&path, text).map(|()| true)
                })
                .await;
            this.update_in(cx, |ws, window, cx| {
                let notification = match result {
                    Ok(true) => Notification::success(format!("Added {label} to .gitignore")),
                    Ok(false) => Notification::info(format!("{label} is already in .gitignore")),
                    Err(err) => Notification::error(format!("Cannot update .gitignore: {err}")),
                };
                window.push_notification(notification, cx);
                ws.reindex(cx);
                ws.refresh_git(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Banner above the change groups while hint folders stay untracked.
    pub(super) fn render_ignore_hints(&self, git: &GitState, cx: &mut Context<Self>) -> Option<AnyElement> {
        if git.ignore_hints.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let rows = git.ignore_hints.iter().enumerate().map(|(ix, hint)| {
            let target = hint.clone();
            h_flex()
                .gap_2()
                .child(
                    Icon::new(IconName::TriangleAlert)
                        .xsmall()
                        .text_color(theme.yellow),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("{}/ · {} untracked", hint.dir, hint.files)),
                )
                .child(
                    Button::new(("ignore-hint-row", ix))
                        .xsmall()
                        .ghost()
                        .label("Add to .gitignore")
                        .on_click(
                            cx.listener(move |ws, _, window, cx| ws.add_to_gitignore(&target, window, cx)),
                        ),
                )
        });
        Some(
            v_flex()
                .mx_2()
                .my_1()
                .p_2()
                .gap_1()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .children(rows)
                .into_any_element(),
        )
    }
}
