//! Git blame in the editor ("Annotate with Git Blame"): turning it on and off, loading it in
//! the background, keeping it on its lines while editing, and the annotation column's actions.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::input::{
    Editor, EditorState, InputEditsEvent, Position, RangeDecoration, RangeDecorationStyle, RopeExt as _,
};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, input};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use vcs::{Blame, BlameGroup, ChangeKind};

use super::Workspace;
use crate::actions::{BlameAction, BlameOp, ToggleGitBlame};
use crate::annotate::{BlameColumn, BlameView, CellRenderer, truncate_author};
use crate::editor::{CenterTab, RevisionTab};

/// Coalesces the reloads of one save or git operation (it also shows up as file events).
const RELOAD_DEBOUNCE: Duration = Duration::from_millis(300);
/// Wait after the last edit before blaming the unsaved text again.
const EDIT_DEBOUNCE: Duration = Duration::from_millis(1200);
/// Approximate width of one character of the column's small monospace text.
const CHAR_WIDTH: f32 = 6.6;

type Loaded = Result<(Blame, HashMap<String, String>)>;

impl Workspace {
    /// The blame of the editor `id` (an editor or revision tab) and its editor state.
    fn blame_target(
        &mut self,
        id: EntityId,
        cx: &App,
    ) -> Option<(&mut BlameView, Entity<EditorState>, bool)> {
        self.tabs.iter_mut().find_map(|tab| match tab {
            CenterTab::Editor(tab) if tab.state.entity_id() == id => {
                let dirty = tab.is_dirty(cx);
                let state = tab.state.clone();
                Some((tab.blame.as_mut()?, state, dirty))
            }
            CenterTab::Revision(tab) if tab.state.entity_id() == id => {
                Some((&mut tab.blame, tab.state.clone(), false))
            }
            _ => None,
        })
    }

    /// The editor state and blame of the active tab, if it is annotated.
    fn active_blame(&self) -> Option<(&BlameView, &Entity<EditorState>)> {
        match self.tabs.get(self.active_tab?)? {
            CenterTab::Editor(tab) => Some((tab.blame.as_ref()?, &tab.state)),
            CenterTab::Revision(tab) => Some((&tab.blame, &tab.state)),
            _ => None,
        }
    }

    /// Annotate / Close Annotations for the active editor.
    pub(super) fn toggle_git_blame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.active_tab else { return };
        let Some(CenterTab::Editor(tab)) = self.tabs.get_mut(ix) else {
            return;
        };
        if let Some(view) = tab.blame.take() {
            if let Some(highlight) = &view.highlight {
                highlight.dispose(cx);
            }
            self.annotated.remove(&tab.path);
            cx.notify();
            return;
        }
        let (rel, path, remote) = (tab.rel.clone(), tab.path.clone(), tab.remote.is_some());
        let Some(git) = &self.git else {
            return self.notify_error("Annotate: the project is not a Git repository".into(), window, cx);
        };
        if remote || git.kind_for(&rel, false) == Some(ChangeKind::Untracked) {
            return self.notify_error(format!("{rel} is not tracked by Git"), window, cx);
        }
        let repo_path = git.repo_path(&rel);
        self.annotated.insert(path);
        self.start_blame(ix, repo_path, window, cx);
    }

    /// Annotates the editor tab `ix` again if it was annotated earlier in this session.
    pub(super) fn restore_blame(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(CenterTab::Editor(tab)) = self.tabs.get(ix) else {
            return;
        };
        if !self.annotated.contains(&tab.path) || tab.blame.is_some() {
            return;
        }
        let Some(git) = &self.git else { return };
        let repo_path = git.repo_path(&tab.rel);
        self.start_blame(ix, repo_path, window, cx);
    }

    fn start_blame(&mut self, ix: usize, repo_path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(CenterTab::Editor(tab)) = self.tabs.get_mut(ix) else {
            return;
        };
        let mut view = BlameView::new(repo_path, None);
        view.edits = Some(cx.subscribe_in(
            &tab.state,
            window,
            |ws, state, event: &InputEditsEvent, window, cx| {
                ws.blame_edited(state.entity_id(), event, window, cx);
            },
        ));
        tab.blame = Some(view);
        let id = tab.state.entity_id();
        self.load_blame(id, Duration::ZERO, window, cx);
    }

    /// Runs blame for the editor `id` after `delay`, replacing a pending run.
    fn load_blame(&mut self, id: EntityId, delay: Duration, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repo) = self.git.as_ref().map(|g| g.repo.clone()) else {
            return;
        };
        let Some((view, state, dirty)) = self.blame_target(id, cx) else {
            return;
        };
        // Unsaved text is blamed as it is, so edited lines show as not committed.
        let contents = dirty.then(|| state.read(cx).value().to_string());
        view.generation += 1;
        let generation = view.generation;
        let (path, rev) = (view.repo_path.clone(), view.rev.clone());
        view.task = Some(cx.spawn_in(window, async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let loaded = cx
                .background_spawn(async move {
                    let blame = repo.blame(&path, rev.as_deref(), contents.as_deref())?;
                    let hashes: Vec<&str> = blame
                        .commits
                        .iter()
                        .filter(|c| !c.is_uncommitted())
                        .map(|c| c.hash.as_str())
                        .collect();
                    // Messages only feed tooltips; the annotations work without them.
                    let messages = repo.commit_messages(&hashes).unwrap_or_default();
                    anyhow::Ok((blame, messages))
                })
                .await;
            this.update_in(cx, |ws, window, cx| {
                ws.blame_loaded(id, generation, loaded, window, cx);
            })
            .ok();
        }));
        cx.notify();
    }

    fn blame_loaded(
        &mut self,
        id: EntityId,
        generation: u64,
        loaded: Loaded,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((view, state, _)) = self.blame_target(id, cx) else {
            return;
        };
        if view.generation != generation {
            return;
        }
        view.task = None;
        match loaded {
            Ok((blame, messages)) => {
                view.blame = Some(Rc::new(blame));
                view.messages = Rc::new(messages);
                refresh_highlight(view, &state, cx);
            }
            // A later run (after an edit or save) keeps the annotations it already has.
            Err(_) if view.blame.is_some() => {}
            Err(err) => {
                let path = view.repo_path.clone();
                self.close_blame(id, cx);
                self.notify_error(format!("Cannot annotate {path}: {err:#}"), window, cx);
            }
        }
        cx.notify();
    }

    fn close_blame(&mut self, id: EntityId, cx: &mut Context<Self>) {
        for tab in &mut self.tabs {
            let CenterTab::Editor(tab) = tab else { continue };
            if tab.state.entity_id() == id
                && let Some(view) = tab.blame.take()
            {
                if let Some(highlight) = &view.highlight {
                    highlight.dispose(cx);
                }
                self.annotated.remove(&tab.path);
            }
        }
    }

    /// Keeps annotations on their lines while typing, then blames the new text once typing stops.
    fn blame_edited(
        &mut self,
        id: EntityId,
        event: &InputEditsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((view, _, _)) = self.blame_target(id, cx) else {
            return;
        };
        if let Some(blame) = view.blame.as_mut() {
            let blame = Rc::make_mut(blame);
            for (edit, _) in event.edits() {
                blame.apply_edit(
                    edit.start_position.row,
                    edit.old_end_position.row,
                    edit.new_end_position.row,
                );
            }
        }
        self.load_blame(id, EDIT_DEBOUNCE, window, cx);
    }

    /// Blames every annotated editor again (after a save, commit, checkout or reload from disk).
    pub(super) fn reload_blames(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids: Vec<EntityId> = self
            .tabs
            .iter()
            .filter_map(|tab| match tab {
                CenterTab::Editor(tab) if tab.blame.is_some() => Some(tab.state.entity_id()),
                _ => None,
            })
            .collect();
        for id in ids {
            self.load_blame(id, RELOAD_DEBOUNCE, window, cx);
        }
    }

    /// A click on an annotation highlights the lines of its commit; a second click clears it.
    fn select_blame_commit(&mut self, id: EntityId, commit: Option<usize>, cx: &mut Context<Self>) {
        let Some((view, state, _)) = self.blame_target(id, cx) else {
            return;
        };
        view.selected = if view.selected == commit { None } else { commit };
        refresh_highlight(view, &state, cx);
        cx.notify();
    }

    pub(super) fn handle_blame_action(
        &mut self,
        action: &BlameAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((view, _)) = self.active_blame() else {
            return;
        };
        let Some(blame) = view.blame.clone() else { return };
        let Some(commit) = blame
            .commit_at(action.line)
            .filter(|c| !c.is_uncommitted())
            .cloned()
        else {
            return;
        };
        match action.op {
            BlameOp::CopyRevision => {
                cx.write_to_clipboard(ClipboardItem::new_string(commit.hash.clone()));
                window.push_notification(Notification::info("Revision number copied"), cx);
            }
            BlameOp::ShowDiff => self.open_log_file_diff(commit.hash, commit.filename, window, cx),
            BlameOp::AnnotatePrevious => {
                let Some((parent, path)) = commit.previous else {
                    let message = format!(
                        "{} added the file; there is no previous revision",
                        commit.short_hash()
                    );
                    window.push_notification(Notification::info(message), cx);
                    return;
                };
                let line = blame.orig_lines.get(action.line).copied().unwrap_or(1);
                self.open_annotated_revision(parent, path, line, window, cx);
            }
        }
    }

    /// Opens `path` at `rev` read-only, annotated, with the caret on `line` (one-based).
    fn open_annotated_revision(
        &mut self,
        rev: String,
        path: String,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.as_ref().map(|g| g.repo.clone()) else {
            return;
        };
        let abs_path = repo.root().join(&path);
        cx.spawn_in(window, async move |this, cx| {
            let (load_rev, load_path) = (rev.clone(), path.clone());
            let loaded = cx
                .background_spawn(async move {
                    let text = repo.file_at(&load_rev, &load_path)?;
                    let blame = repo.blame(&load_path, Some(&load_rev), None)?;
                    let hashes: Vec<&str> = blame.commits.iter().map(|c| c.hash.as_str()).collect();
                    let messages = repo.commit_messages(&hashes).unwrap_or_default();
                    anyhow::Ok((text, blame, messages))
                })
                .await;
            this.update_in(cx, |ws, window, cx| match loaded {
                Ok((text, blame, messages)) => {
                    let language = crate::editor::language_for(&abs_path);
                    let indent = ws.indent_style(&abs_path, &language, cx);
                    let state = crate::editor::new_editor_state(text, &language, indent, window, cx);
                    state.update(cx, |state, cx| {
                        let last = state.text().lines_len().saturating_sub(1);
                        let line = line.saturating_sub(1).min(last) as u32;
                        state.set_cursor_position(Position::new(line, 0), window, cx);
                    });
                    let name = path.rsplit('/').next().unwrap_or(&path);
                    let short = rev.get(..8).unwrap_or(&rev);
                    let mut view = BlameView::new(path.clone(), Some(rev.clone()));
                    view.blame = Some(Rc::new(blame));
                    view.messages = Rc::new(messages);
                    ws.tabs.push(CenterTab::Revision(RevisionTab {
                        title: format!("{name} @ {short}"),
                        state,
                        blame: view,
                    }));
                    let ix = ws.tabs.len() - 1;
                    ws.activate_tab(ix, window, cx);
                }
                Err(err) => ws.notify_error(format!("Cannot open {path} at {rev}: {err:#}"), window, cx),
            })
            .ok();
        })
        .detach();
    }

    /// The editor of a file or revision tab, with the annotation column on its left when the
    /// file is annotated.
    pub(super) fn render_annotated_editor(
        &self,
        state: &Entity<EditorState>,
        blame: Option<&BlameView>,
        editor: Editor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let annotated = blame.is_some();
        let editor = editor.context_menu(editor_menu(state.clone(), annotated));
        let Some(view) = blame else {
            return editor.into_any_element();
        };
        let theme = cx.theme();
        let (border, background, font, muted) = (
            theme.border,
            theme.background,
            theme.mono_font_family.clone(),
            theme.muted_foreground,
        );
        let width = px(view.width_chars() as f32 * CHAR_WIDTH + 12.);
        let column = div()
            .w(width)
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(border)
            .bg(background)
            .font_family(font)
            .text_xs()
            .map(|el| match &view.blame {
                Some(blame) => {
                    let groups = Rc::new(blame.groups());
                    let render = self.blame_cell_renderer(view, state.entity_id(), cx);
                    el.child(BlameColumn::new(state.clone(), groups, render))
                }
                None => el.p_1().text_color(muted).child("Annotating…"),
            });
        // The editor comes first in the tree (laid out before the column reads its lines);
        // `flex_row_reverse` still shows the column on the left.
        h_flex()
            .size_full()
            .flex_row_reverse()
            .child(div().flex_1().min_w_0().h_full().child(editor))
            .child(column)
            .into_any_element()
    }

    fn blame_cell_renderer(&self, view: &BlameView, id: EntityId, cx: &mut Context<Self>) -> CellRenderer {
        let Some(blame) = view.blame.clone() else {
            return Rc::new(|_, _, _, _| div().into_any_element());
        };
        let messages = view.messages.clone();
        let selected = view.selected;
        let width_chars = view.width_chars();
        let theme = cx.theme();
        let (warm, muted, fg, new_color, accent, separator) = (
            theme.warning,
            theme.muted_foreground,
            theme.foreground,
            theme.success,
            theme.primary,
            theme.border.opacity(0.6),
        );
        let weak = cx.entity().downgrade();
        let focus = self.focus_handle.clone();
        Rc::new(move |group: BlameGroup, line_height, _, _| {
            let commit = group.commit.and_then(|ix| blame.commits.get(ix));
            let uncommitted = commit.is_none_or(vcs::BlameCommit::is_uncommitted);
            let is_selected = selected.is_some() && group.commit == selected && !uncommitted;
            let background = if is_selected {
                accent.opacity(0.25)
            } else if uncommitted {
                new_color.opacity(0.12)
            } else {
                // Newer commits are warmer; old ones fade into the background.
                warm.opacity(0.03 + 0.22 * group.commit.map_or(0.0, |ix| blame.recency(ix)))
            };
            let label = match commit {
                _ if uncommitted => div().italic().text_color(new_color).child("Not committed yet"),
                Some(c) => {
                    let date = vcs::format_date(c.author_time, &c.author_tz);
                    let author = truncate_author(&c.author, width_chars);
                    div()
                        .text_color(if is_selected { fg } else { muted })
                        .child(format!("{date} {author}"))
                }
                None => div(),
            };
            let tooltip = commit.filter(|_| !uncommitted).map(|c| {
                let message = messages
                    .get(&c.hash)
                    .cloned()
                    .unwrap_or_else(|| c.summary.clone());
                format!(
                    "{}\n{} <{}>\n{}\n\n{}",
                    c.hash,
                    c.author,
                    c.author_mail,
                    vcs::format_date_time(c.author_time, &c.author_tz),
                    message
                )
            });
            let has_previous = commit.is_some_and(|c| c.previous.is_some());
            let (weak, focus, line) = (weak.clone(), focus.clone(), group.start);
            let cell = div()
                .id(SharedString::from(format!("blame-{}", group.start)))
                .size_full()
                .px_1p5()
                .bg(background)
                .when(group.start > 0, |el| el.border_t_1().border_color(separator))
                .child(
                    div()
                        .h(line_height)
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(label),
                )
                .when_some(tooltip, |el, text| {
                    el.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
                })
                .on_click({
                    let commit = group.commit.filter(|_| !uncommitted);
                    move |_, _, cx| {
                        weak.update(cx, |ws, cx| ws.select_blame_commit(id, commit, cx))
                            .ok();
                    }
                });
            if uncommitted {
                return cell.into_any_element();
            }
            cell.context_menu(move |menu, _, _| {
                let action = |op| Box::new(BlameAction { op, line }) as Box<dyn Action>;
                menu.action_context(focus.clone())
                    .menu("Copy Revision Hash", action(BlameOp::CopyRevision))
                    .menu("Show Commit Diff", action(BlameOp::ShowDiff))
                    .menu_with_disabled(
                        "Annotate Previous Revision",
                        action(BlameOp::AnnotatePrevious),
                        !has_previous,
                    )
            })
            .into_any_element()
        })
    }
}

/// Highlights the lines of the selected commit in the editor, or clears the highlight.
fn refresh_highlight(view: &mut BlameView, state: &Entity<EditorState>, cx: &mut App) {
    let color = cx.theme().primary.opacity(0.12);
    let marks = match (view.selected, &view.blame) {
        (Some(commit), Some(blame)) => {
            let text = state.read(cx).text();
            let len = text.len();
            blame
                .groups()
                .iter()
                .filter(|g| g.commit == Some(commit))
                .map(|g| {
                    let start = text.line_start_offset(g.start);
                    let end = if g.start + g.len < text.lines_len() {
                        text.line_start_offset(g.start + g.len)
                    } else {
                        len
                    };
                    RangeDecoration::new(start..end)
                        .with_style(RangeDecorationStyle::Fill)
                        .with_color(color)
                })
                .collect()
        }
        _ => Vec::new(),
    };
    match &view.highlight {
        Some(collection) => collection.set(marks, cx),
        None if !marks.is_empty() => {
            view.highlight = Some(state.update(cx, |state, cx| {
                state.create_range_decorations_collection(marks, cx)
            }));
        }
        None => {}
    }
}

/// The editor's right-click menu: the usual editing items plus Annotate. A click in the
/// line-number gutter shows only the gutter's item, as in JetBrains IDEs.
fn editor_menu(
    state: Entity<EditorState>,
    annotated: bool,
) -> impl Fn(NativeMenu, &mut Window, &mut App) -> NativeMenu {
    move |menu, window, cx| {
        let annotate = if annotated {
            "Close Annotations"
        } else {
            "Annotate with Git Blame"
        };
        let editor = state.read(cx);
        let in_gutter = match (editor.text_bounds(), editor.text_origin_offset()) {
            (Some(bounds), Some(gutter)) => window.mouse_position().x < bounds.left() + gutter,
            _ => false,
        };
        if in_gutter {
            return menu.menu(annotate, Box::new(ToggleGitBlame));
        }
        let has_selection = !editor.selected_range().is_empty();
        menu.menu("Go to Definition", Box::new(input::GoToDefinition))
            .menu("Show Code Actions", Box::new(input::ToggleCodeActions))
            .separator()
            .menu_with_disabled("Cut", !has_selection, Box::new(input::Cut))
            .menu_with_disabled("Copy", !has_selection, Box::new(input::Copy))
            .menu("Paste", Box::new(input::Paste))
            .separator()
            .menu("Select All", Box::new(input::SelectAll))
            .separator()
            .menu(annotate, Box::new(ToggleGitBlame))
    }
}
