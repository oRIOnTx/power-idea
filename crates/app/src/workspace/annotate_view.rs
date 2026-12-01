//! How annotations look: the column beside the editor, its cells and menus, and the editor's
//! right-click menu with Annotate.

use std::rc::Rc;

use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex, input};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use vcs::BlameGroup;

use super::Workspace;
use crate::actions::{BlameAction, BlameOp, ToggleGitBlame};
use crate::annotate::{
    BAR_WIDTH, BlameColumn, BlameView, CELL_CHROME, CellPalette, CellRenderer, CommitTooltip, initials_badge,
    truncate_author,
};

/// Approximate width of one character of the column's small monospace text.
const CHAR_WIDTH: f32 = 6.6;

impl Workspace {
    /// The editor of a file or revision tab, with the annotation column on its left when the
    /// file is annotated. A double click on the line-number gutter turns annotations on or off.
    pub(super) fn render_annotated_editor(
        &self,
        state: &Entity<EditorState>,
        blame: Option<&BlameView>,
        editor: Editor,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let annotated = blame.is_some();
        let weak = cx.entity().downgrade();
        let gutter_state = state.clone();
        let editor = div()
            .size_full()
            .capture_any_mouse_down(move |event, window, cx| {
                if event.button != MouseButton::Left
                    || event.click_count != 2
                    || !in_gutter(&gutter_state, event.position, cx)
                {
                    return;
                }
                cx.stop_propagation();
                weak.update(cx, |ws, cx| ws.toggle_git_blame(window, cx)).ok();
            })
            .child(editor.context_menu(editor_menu(state.clone(), annotated)));
        let Some(view) = blame else {
            return editor.into_any_element();
        };
        let theme = cx.theme();
        let (border, background, font, muted) = (
            theme.border,
            theme.tab_bar,
            theme.mono_font_family.clone(),
            theme.muted_foreground,
        );
        let width = px(view.width_chars() as f32 * CHAR_WIDTH + CELL_CHROME);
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
                None => el.px_2().py_1().italic().text_color(muted).child("Annotating…"),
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
        let palette = Rc::new(CellPalette::new(cx));
        let weak = cx.entity().downgrade();
        let focus = self.focus_handle.clone();
        Rc::new(move |group: BlameGroup, line_height, _, _| {
            let p = &palette;
            let commit = group.commit.and_then(|ix| blame.commits.get(ix));
            let uncommitted = commit.is_none_or(vcs::BlameCommit::is_uncommitted);
            let is_selected = selected.is_some() && group.commit == selected && !uncommitted;
            let recency = group.commit.map_or(0.0, |ix| blame.recency(ix));
            // The bar on the left carries the age: warm and strong for new commits, faint for old.
            let (bar, background) = if is_selected {
                (p.accent, p.accent.opacity(0.16))
            } else if uncommitted {
                (p.new, p.new.opacity(0.08))
            } else {
                (
                    p.warm.opacity(0.2 + 0.8 * recency),
                    p.warm.opacity(0.02 + 0.07 * recency),
                )
            };
            let label = match commit {
                Some(c) if !uncommitted => {
                    let color = p.author_color(&c.author);
                    h_flex()
                        .w_full()
                        .gap_1p5()
                        .child(initials_badge(&c.author, color, line_height))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis()
                                .text_color(if is_selected { p.fg } else { p.fg.opacity(0.85) })
                                .child(truncate_author(&c.author, width_chars)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(p.muted)
                                .child(vcs::format_date(c.author_time, &c.author_tz)),
                        )
                }
                _ => h_flex()
                    .w_full()
                    .gap_1p5()
                    .child(div().size(px(6.)).rounded_full().bg(p.new))
                    .child(div().italic().text_color(p.new).child("Not committed yet")),
            };
            let tooltip = commit
                .filter(|_| !uncommitted)
                .map(|c| CommitTooltip::new(c, &messages, p));
            let has_previous = commit.is_some_and(|c| c.previous.is_some());
            let (weak, focus, line) = (weak.clone(), focus.clone(), group.start);
            let hover = p.hover;
            let cell = div()
                .id(SharedString::from(format!("blame-{}", group.start)))
                .size_full()
                .flex()
                .bg(background)
                .hover(move |style| style.bg(hover))
                .cursor_pointer()
                .when(group.start > 0, |el| el.border_t_1().border_color(p.separator))
                .child(div().w(px(BAR_WIDTH)).h_full().flex_shrink_0().bg(bar))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(line_height)
                        .px_1p5()
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(label),
                )
                .when_some(tooltip, |el, tooltip| {
                    el.tooltip(move |window, cx| {
                        let tooltip = tooltip.clone();
                        Tooltip::element(move |_, _| tooltip.render()).build(window, cx)
                    })
                })
                .on_click({
                    let commit = group.commit.filter(|_| !uncommitted);
                    move |event, window, cx| {
                        // Like the gutter: a double click closes the annotations.
                        if event.click_count() == 2 {
                            weak.update(cx, |ws, cx| ws.toggle_git_blame(window, cx)).ok();
                            return;
                        }
                        weak.update(cx, |ws, cx| ws.select_blame_commit(id, commit, cx))
                            .ok();
                    }
                });
            cell.context_menu(move |menu, _, _| {
                let action = |op| Box::new(BlameAction { op, line }) as Box<dyn Action>;
                let menu = menu.action_context(focus.clone());
                let menu = if uncommitted {
                    menu
                } else {
                    menu.menu("Copy Revision Hash", action(BlameOp::CopyRevision))
                        .menu("Show Commit Diff", action(BlameOp::ShowDiff))
                        .menu_with_disabled(
                            "Annotate Previous Revision",
                            action(BlameOp::AnnotatePrevious),
                            !has_previous,
                        )
                        .separator()
                };
                menu.menu("Close Annotations", Box::new(ToggleGitBlame))
            })
            .into_any_element()
        })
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
        if in_gutter(&state, window.mouse_position(), cx) {
            return menu.menu(annotate, Box::new(ToggleGitBlame));
        }
        let editor = state.read(cx);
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

/// Whether `position` (window coordinates) is in the editor's line-number gutter.
fn in_gutter(state: &Entity<EditorState>, position: Point<Pixels>, cx: &App) -> bool {
    let editor = state.read(cx);
    match (editor.text_bounds(), editor.text_origin_offset()) {
        (Some(bounds), Some(gutter)) => bounds.contains(&position) && position.x < bounds.left() + gutter,
        _ => false,
    }
}
