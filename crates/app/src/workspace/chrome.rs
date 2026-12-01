//! Window chrome: title bar widgets and the status bar.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::status_bar::StatusBar;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, TitleBar, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::Workspace;
use crate::actions::*;
use crate::language::ServerStatus;
use crate::palette::PaletteMode;
use crate::style;

impl Workspace {
    pub(super) fn render_title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let run_widget = self.render_run_widget(cx).into_any_element();
        let conflict_chip = self.render_conflict_chip(cx);
        // JetBrains-style widget: label + chevron, opens a picker.
        let widget = |id: &'static str, label: String, tooltip: &'static str| {
            Button::new(id)
                .ghost()
                .xsmall()
                .label(label)
                .dropdown_caret(true)
                .tooltip(tooltip)
        };
        let branch_widget = self.git.as_ref().map(|g| {
            let name = g.status.branch.clone().unwrap_or_else(|| "detached".into());
            let (ahead, behind) = (g.status.ahead, g.status.behind);
            let tooltip = if ahead > 0 {
                "Branches — commits to push"
            } else {
                "Branches"
            };
            let trigger = widget("branch-widget", format!("⎇ {name}"), tooltip)
                .children(style::tracking_arrows(ahead, behind, cx));
            self.render_branches_popover(trigger, cx)
        });
        let theme = cx.theme();
        let file = self.active().map(|tab| tab.rel.clone());
        let focus = self.focus_handle.clone();
        let tool = |id: &'static str, icon: IconName, action: Box<dyn Action>, tooltip: &'static str| {
            let focus = focus.clone();
            style::icon_button_sized(id, icon, tooltip, style::BUTTON_TITLE_BAR).on_click(
                move |_, window, cx| {
                    // Actions route along the focus path, so make sure it runs through the workspace.
                    if !focus.contains_focused(window, cx) {
                        focus.focus(window, cx);
                    }
                    window.dispatch_action(action.boxed_clone(), cx);
                },
            )
        };

        // Traffic lights are hidden in full screen, so drop the space reserved for them.
        let title_bar = if window.is_fullscreen() {
            TitleBar::new().pl_3()
        } else {
            TitleBar::new()
        };
        title_bar.child(
            h_flex()
                .w_full()
                .pr_2()
                .gap_1()
                .text_sm()
                .child(style::signal_dot(theme.primary))
                .child(
                    widget("project-widget", self.project_name(), "Recent Projects").on_click(cx.listener(
                        |this, _, window, cx| this.open_palette(PaletteMode::RecentProjects, window, cx),
                    )),
                )
                .children(branch_widget)
                .children(conflict_chip)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_center()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .children(file),
                )
                .child(run_widget)
                .child(div().w(px(1.)).h(px(16.)).mx_1().bg(theme.border))
                .child(tool(
                    "tb-search",
                    IconName::Search,
                    Box::new(SearchEverywhere),
                    "Search Everywhere (⇧⇧)",
                ))
                .child(div().w(px(1.)).h(px(16.)).mx_1().bg(theme.border))
                .child(tool(
                    "tb-open",
                    IconName::FolderOpen,
                    Box::new(OpenProject),
                    "Open File or Project…",
                )),
        )
    }

    /// The branch widget opens the Branches popup right under itself, as in JetBrains.
    fn render_branches_popover(&self, trigger: Button, cx: &mut Context<Self>) -> Popover {
        let popup = self.branches_popup();
        let workspace = cx.entity().downgrade();
        Popover::new("branches-popover")
            .anchor(Anchor::TopLeft)
            // The list and the branch submenu draw their own cards, side by side.
            .appearance(false)
            .open(popup.is_some())
            .on_open_change(move |open, window, cx| {
                let open = *open;
                workspace
                    .update(cx, |ws, cx| match (open, ws.branches_popup.is_some()) {
                        (true, false) => ws.open_branches(window, cx),
                        (false, true) => ws.close_branches(cx),
                        _ => {}
                    })
                    .ok();
            })
            .trigger(trigger)
            .content(move |_, _, _| match &popup {
                Some(popup) => popup.clone().into_any_element(),
                None => div().into_any_element(),
            })
    }

    /// "Merging · 2 conflicts" next to the branch while conflicts or an operation are pending.
    fn render_conflict_chip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let operation = self.git.as_ref()?.operation;
        let conflicts = self.conflicted_paths().len();
        if operation.is_none() && conflicts == 0 {
            return None;
        }
        let theme = cx.theme();
        let color = if conflicts > 0 {
            theme.danger
        } else {
            theme.warning
        };
        let state = operation.map(vcs::Operation::label);
        let text = match (state, conflicts) {
            (Some(op), 0) => format!("{op}: resolved — continue"),
            (Some(op), n) => format!("{op}: {n} conflict{}", if n == 1 { "" } else { "s" }),
            (None, n) => format!("{n} conflict{}", if n == 1 { "" } else { "s" }),
        };
        Some(
            h_flex()
                .id("conflict-chip")
                .gap_1()
                .px_2()
                .h(px(22.))
                .rounded_sm()
                .text_xs()
                .text_color(color)
                .bg(color.opacity(0.12))
                .border_1()
                .border_color(color.opacity(0.4))
                .cursor_pointer()
                .hover(|s| s.bg(color.opacity(0.2)))
                .child(Icon::new(IconName::TriangleAlert).xsmall())
                .child(text)
                .tooltip(|window, cx| Tooltip::new("Resolve Conflicts").build(window, cx))
                .on_click(cx.listener(|ws, _, window, cx| ws.open_conflicts(None, window, cx)))
                .into_any_element(),
        )
    }

    pub(super) fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mcp_port = cx
            .try_global::<crate::mcp_bridge::McpStatus>()
            .and_then(|s| s.port);
        let mcp = h_flex()
            .id("mcp-status")
            .gap_1p5()
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .hover(|s| s.bg(cx.theme().muted))
            .child(match mcp_port {
                Some(_) => style::signal_dot(cx.theme().green),
                None => div().size(px(6.)).rounded_full().bg(cx.theme().muted_foreground),
            })
            .child("MCP")
            .on_click(cx.listener(|_, _, window, cx| crate::mcp_bridge::copy_claude_command(window, cx)));
        let left = h_flex()
            .min_w_0()
            .gap_3()
            .child(self.render_breadcrumbs(cx))
            .children(self.render_index_progress())
            .children(self.render_git_busy(cx));
        let right = self.active().map(|tab| {
            let pos = tab.state.read(cx).cursor_position();
            h_flex()
                .gap_4()
                .child(format!("{}:{}", pos.line + 1, pos.character + 1))
                .child(tab.language.clone())
                .child("UTF-8")
        });
        let servers = h_flex().gap_3().children(
            self.lsp
                .statuses()
                .into_iter()
                .map(|(id, status, fallback)| self.render_server_status(id, status, fallback, cx)),
        );
        StatusBar::new()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .left(left)
            .right(right.unwrap_or_else(h_flex).child(servers).child(mcp))
    }

    /// "Indexing… 12 340 files" with a bar once the total can be estimated.
    fn render_index_progress(&self) -> Option<AnyElement> {
        let progress = self.indexer.progress.as_ref()?;
        let found = progress.found.load(std::sync::atomic::Ordering::Relaxed);
        let label = format!("Indexing… {found} files");
        let chip = h_flex().gap_1p5().whitespace_nowrap().child(label);
        let chip = match progress.percent() {
            Some(percent) => chip.child(
                div()
                    .w(px(80.))
                    .child(Progress::new("index-progress").value(percent)),
            ),
            None => chip,
        };
        Some(chip.into_any_element())
    }

    /// Status bar chip for one language server: starting / indexing / ready / failed.
    fn render_server_status(
        &self,
        id: String,
        status: ServerStatus,
        fallback: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let (dot, label) = match &status {
            ServerStatus::Starting => (
                div().size(px(6.)).rounded_full().bg(theme.yellow),
                format!("{id} · starting…"),
            ),
            ServerStatus::Working { title, percentage } => (
                style::signal_dot(theme.yellow),
                match percentage {
                    Some(p) => format!("{id} · {} {p}%", title.to_lowercase()),
                    None => format!("{id} · {}…", title.to_lowercase()),
                },
            ),
            ServerStatus::Ready if fallback => (style::signal_dot(theme.yellow), format!("{id} · fallback")),
            ServerStatus::Ready => (style::signal_dot(theme.primary), id.clone()),
            ServerStatus::Failed(_) => (
                div().size(px(6.)).rounded_full().bg(theme.danger),
                format!("{id} · failed"),
            ),
        };
        let failed = matches!(status, ServerStatus::Failed(_));
        h_flex()
            .id(SharedString::from(format!("lsp-status-{id}")))
            .gap_1p5()
            .px_1()
            .rounded_sm()
            .when(failed, |el| {
                el.text_color(theme.danger)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.muted))
            })
            .child(dot)
            .child(label)
            .when(failed, |el| {
                el.tooltip(|window, cx| Tooltip::new("Click to restart").build(window, cx))
                    .on_click(cx.listener(move |ws, _, _, cx| ws.restart_language_server(&id, cx)))
            })
            .into_any_element()
    }
}
