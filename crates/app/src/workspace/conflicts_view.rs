//! Conflicts tab layout: operation bar (Continue / Abort), conflicted files on the
//! left, and the merge panel with Yours | Theirs per chunk on the right.

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use vcs::{ConflictSegment, Operation, Side};

use super::Workspace;
use super::conflicts_chunk::tinted_button;
use crate::actions::GitLogOp;
use crate::style::{glow, lucide};

/// Unchanged lines shown around each conflict.
const CONTEXT_LINES: usize = 3;

/// Lines of unchanged text to show: (head, number hidden, tail).
fn elide(text: &str, head: usize, tail: usize) -> (String, usize, String) {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= head + tail {
        return (lines.join("\n"), 0, String::new());
    }
    let (first, rest) = lines.split_at(head);
    let (hidden, last) = rest.split_at(rest.len() - tail);
    (first.join("\n"), hidden.len(), last.join("\n"))
}

/// Column titles for (ours, theirs): in a rebase "ours" is the branch being rebased onto.
fn side_titles(operation: Option<Operation>) -> (&'static str, &'static str) {
    match operation {
        Some(Operation::Rebase) => ("Upstream (ours)", "Your commit (theirs)"),
        _ => ("Yours", "Theirs"),
    }
}

impl Workspace {
    pub(super) fn render_conflicts_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let paths = self.conflicted_paths();
        let operation = self.git.as_ref().and_then(|g| g.operation);
        let content = if paths.is_empty() && self.conflicts.selected.is_none() {
            self.render_all_resolved(operation, cx).into_any_element()
        } else {
            h_flex()
                .flex_1()
                .min_h_0()
                .items_start()
                .child(self.render_conflict_files(&paths, cx))
                .child(div().w(px(1.)).h_full().bg(cx.theme().border))
                .child(self.render_merge_panel(operation, cx))
                .into_any_element()
        };
        v_flex()
            .size_full()
            .child(self.render_operation_bar(operation, paths.len(), cx))
            .child(content)
            .into_any_element()
    }

    fn continue_button(&self, op: Operation, enabled: bool, cx: &mut Context<Self>) -> Button {
        Button::new("conflicts-continue")
            .primary()
            .small()
            .icon(lucide("git-merge"))
            .label(format!("Continue {}", op.label()))
            .disabled(!enabled)
            .when(enabled, |b| b.shadow(glow(cx.theme().primary, 0.8)))
            .when(!enabled, |b| b.tooltip("Resolve every conflicted file first"))
            .on_click(cx.listener(|ws, _, window, cx| {
                ws.conflict_operation(GitLogOp::ContinueOperation, window, cx);
            }))
    }

    fn abort_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("conflicts-abort")
            .ghost()
            .small()
            .label("Abort…")
            .on_click(cx.listener(|ws, _, window, cx| {
                ws.conflict_operation(GitLogOp::AbortOperation, window, cx);
            }))
    }

    fn render_operation_bar(
        &self,
        operation: Option<Operation>,
        conflicts: usize,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let text = match (operation, conflicts) {
            (Some(op), 0) => format!("{} in progress · all conflicts resolved", op.label()),
            (Some(op), n) => format!("{} in progress · {n} conflicted file{}", op.label(), plural(n)),
            (None, 0) => "No conflicts".to_string(),
            (None, n) => format!("{n} conflicted file{}", plural(n)),
        };
        let color = if conflicts > 0 { theme.warning } else { theme.green };
        h_flex()
            .px_3()
            .py_1p5()
            .gap_2()
            .text_sm()
            .border_b_1()
            .border_color(theme.border)
            .bg(color.opacity(0.10))
            .child(
                lucide(if conflicts > 0 {
                    "triangle-alert"
                } else {
                    "circle-check"
                })
                .small()
                .text_color(color),
            )
            .child(div().flex_1().child(text))
            .when_some(operation, |bar, op| {
                bar.child(self.continue_button(op, conflicts == 0, cx))
                    .child(self.abort_button(cx))
            })
    }

    /// The last step: every file is resolved, the operation waits to be continued.
    fn render_all_resolved(&self, operation: Option<Operation>, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (title, hint) = match operation {
            Some(op) => (
                "All conflicts resolved".to_string(),
                format!(
                    "The resolved files are staged. Continue the {} to commit the result.",
                    op.label().to_lowercase()
                ),
            ),
            None => (
                "No conflicts".to_string(),
                "There is nothing to resolve.".to_string(),
            ),
        };
        v_flex()
            .flex_1()
            .w_full()
            .items_center()
            .justify_center()
            .gap_3()
            .child(lucide("circle-check-big").size(px(44.)).text_color(theme.green))
            .child(div().text_lg().child(title))
            .child(div().text_sm().text_color(theme.muted_foreground).child(hint))
            .when_some(operation, |el, op| {
                el.child(
                    h_flex()
                        .mt_2()
                        .gap_2()
                        .child(self.continue_button(op, true, cx))
                        .child(self.abort_button(cx)),
                )
            })
            .with_animation(
                "conflicts-all-resolved",
                Animation::new(Duration::from_millis(280)).with_easing(ease_in_out),
                |el, t| el.opacity(t).mt(px(16. * (1. - t))),
            )
    }

    fn render_conflict_files(&self, paths: &[String], cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = cx.theme();
        let selected = self.conflicts.selected.clone();
        v_flex()
            .id("conflict-files")
            .w(px(260.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .py_1()
            .children(paths.iter().enumerate().map(|(ix, path)| {
                let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
                let active = selected.as_deref() == Some(path.as_str());
                let path = path.clone();
                h_flex()
                    .id(("conflict-file", ix))
                    .mx_1()
                    .px_2()
                    .h(px(28.))
                    .gap_2()
                    .rounded(theme.radius)
                    .text_sm()
                    .cursor_pointer()
                    .when(active, |el| el.bg(theme.list_active))
                    .when(!active, |el| el.hover(|s| s.bg(theme.list_hover)))
                    .child(div().flex_none().text_color(theme.red).child(name.to_string()))
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(dir.to_string()),
                    )
                    .on_click(cx.listener(move |ws, _, _, cx| ws.select_conflict(path.clone(), cx)))
            }))
            .when(paths.is_empty(), |el| {
                el.child(
                    div()
                        .p_3()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("Nothing to resolve"),
                )
            })
    }

    fn render_merge_panel(&self, operation: Option<Operation>, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let state = &self.conflicts;
        let Some(path) = state.selected.clone() else {
            return v_flex().flex_1();
        };
        let total = state.choices.len();
        let resolved = state.resolved_count();
        let titles = side_titles(operation);
        let done = total > 0 && resolved == total;
        let progress_color = if done { theme.green } else { theme.warning };
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", &path));
        let header = v_flex()
            .gap_1p5()
            .px_3()
            .pt_2()
            .pb_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_base().child(name.to_string()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(dir.to_string()),
                    )
                    .child(
                        Button::new("open-in-editor")
                            .ghost()
                            .xsmall()
                            .icon(lucide("file-pen"))
                            .label("Open in Editor")
                            .tooltip("Resolve by hand, then Mark as Resolved")
                            .on_click(
                                cx.listener(|ws, _, window, cx| ws.open_conflict_in_editor(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("mark-resolved")
                            .ghost()
                            .xsmall()
                            .label("Mark as Resolved")
                            .tooltip("Stage the file after resolving it in the editor")
                            .on_click(cx.listener(|ws, _, window, cx| ws.mark_conflict_resolved(window, cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Take the whole file:")
                    .child(
                        tinted_button("accept-ours", theme.primary, cx)
                            .xsmall()
                            .label(format!("Accept {}", titles.0))
                            .on_click(cx.listener(|ws, _, window, cx| {
                                ws.accept_conflict_side(Side::Ours, window, cx);
                            })),
                    )
                    .child(
                        tinted_button("accept-theirs", theme.green, cx)
                            .xsmall()
                            .label(format!("Accept {}", titles.1))
                            .on_click(cx.listener(|ws, _, window, cx| {
                                ws.accept_conflict_side(Side::Theirs, window, cx);
                            })),
                    ),
            )
            .when(total > 0, |el| {
                el.child(
                    div().h(px(3.)).w_full().rounded_full().bg(theme.border).child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(progress_color)
                            .w(relative(resolved as f32 / total as f32)),
                    ),
                )
            });

        let last = state.segments.len().saturating_sub(1);
        let mut chunk = 0;
        let mut body = Vec::new();
        for (ix, segment) in state.segments.iter().enumerate() {
            match segment {
                ConflictSegment::Common(text) => {
                    let head = if ix == 0 { 0 } else { CONTEXT_LINES };
                    let tail = if ix == last { 0 } else { CONTEXT_LINES };
                    body.push(self.render_context(text, head, tail, cx));
                }
                ConflictSegment::Conflict(c) => {
                    let choice = state.choices.get(chunk).copied().flatten();
                    body.push(self.render_chunk(chunk, total, c, choice, titles, cx));
                    chunk += 1;
                }
            }
        }
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(header)
            .child(
                v_flex()
                    .id("merge-body")
                    .flex_1()
                    .overflow_y_scroll()
                    .p_3()
                    .gap_2()
                    .children(body),
            )
            .child(self.render_merge_footer(name, total, resolved, cx))
    }

    /// The next step for the selected file: what is left to choose, or Apply once it is all chosen.
    fn render_merge_footer(
        &self,
        name: &str,
        total: usize,
        resolved: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let done = total > 0 && resolved == total;
        let (icon, color, text) = match (&self.conflicts.error, total) {
            (Some(err), _) => (
                "circle-alert",
                theme.warning,
                format!("Cannot show the text ({err}); take a whole version above"),
            ),
            (None, 0) => (
                "circle-alert",
                theme.warning,
                "No conflict markers left: take a whole version or Mark as Resolved".to_string(),
            ),
            (None, _) if done => (
                "circle-check",
                theme.green,
                format!("{name} is resolved. Apply to save and stage it"),
            ),
            (None, _) => (
                "mouse-pointer-click",
                theme.warning,
                format!("Click the version to keep in each conflict · {resolved} of {total} chosen"),
            ),
        };
        let bar = h_flex()
            .flex_none()
            .px_3()
            .py_2()
            .gap_2()
            .text_sm()
            .border_t_1()
            .border_color(theme.border)
            .bg(color.opacity(if done { 0.12 } else { 0.06 }))
            .child(lucide(icon).small().text_color(color))
            .child(div().flex_1().min_w_0().child(text))
            .when(total > 0, |bar| {
                bar.child(
                    Button::new("apply-merge")
                        .primary()
                        .small()
                        .icon(lucide("check"))
                        .label("Apply")
                        .disabled(!done)
                        .when(done, |b| b.shadow(glow(theme.primary, 0.8)))
                        .on_click(cx.listener(|ws, _, window, cx| ws.apply_merge(window, cx))),
                )
            });
        if done {
            // Fades in each time the file becomes fully chosen, drawing the eye to Apply.
            bar.with_animation(
                "merge-footer-ready",
                Animation::new(Duration::from_millis(240)).with_easing(ease_in_out),
                |el, t| el.opacity(0.4 + 0.6 * t),
            )
            .into_any_element()
        } else {
            bar.into_any_element()
        }
    }

    fn render_context(&self, text: &str, head: usize, tail: usize, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let (top, hidden, bottom) = elide(text, head, tail);
        let code = |text: String| {
            div()
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .text_color(theme.muted_foreground)
                .whitespace_nowrap()
                .child(text)
        };
        v_flex()
            .px_2()
            .when(!top.is_empty(), |el| el.child(code(top)))
            .when(hidden > 0, |el| {
                el.child(
                    div()
                        .py_0p5()
                        .text_xs()
                        .text_color(theme.muted_foreground.opacity(0.7))
                        .child(format!("⋯ {hidden} unchanged line{}", plural(hidden))),
                )
            })
            .when(!bottom.is_empty(), |el| el.child(code(bottom)))
            .into_any_element()
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

#[cfg(test)]
mod tests {
    use super::{elide, side_titles};
    use vcs::Operation;

    #[test]
    fn elides_long_context() {
        assert_eq!(elide("a\nb\n", 3, 3), ("a\nb".into(), 0, String::new()));
        let text = "1\n2\n3\n4\n5\n6\n7\n8\n";
        assert_eq!(elide(text, 2, 2), ("1\n2".into(), 4, "7\n8".into()));
        assert_eq!(elide(text, 0, 3), (String::new(), 5, "6\n7\n8".into()));
    }

    #[test]
    fn names_sides_by_operation() {
        assert_eq!(side_titles(Some(Operation::Merge)).0, "Yours");
        assert_eq!(side_titles(Some(Operation::Rebase)).1, "Your commit (theirs)");
    }
}
