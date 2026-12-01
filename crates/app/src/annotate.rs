//! Git blame annotations ("Annotate"): the per-editor state and the column drawn left of the
//! line numbers, which follows the editor's own line layout (scrolling, folds, soft wrap).

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::input::{EditorState, RangeDecorationCollection, RopeExt as _};
use gpui_kit::*;
use vcs::{Blame, BlameGroup};

/// Characters of the author name shown at most; longer names are truncated.
const MAX_AUTHOR_CHARS: usize = 16;
/// `YYYY-MM-DD` and a space.
const DATE_CHARS: usize = 11;

/// Blame annotations of one editor.
pub struct BlameView {
    /// The file's path relative to the repository root.
    pub repo_path: String,
    /// The revision shown, or `None` for the working tree.
    pub rev: Option<String>,
    /// `None` while the first blame is loading.
    pub blame: Option<Rc<Blame>>,
    /// Full commit messages, for tooltips.
    pub messages: Rc<HashMap<String, String>>,
    /// The commit whose lines are highlighted (clicked annotation).
    pub selected: Option<usize>,
    /// Bumped on every reload, so a slower earlier run cannot overwrite a newer one.
    pub generation: u64,
    pub highlight: Option<RangeDecorationCollection>,
    /// The pending (debounced) reload; dropping it cancels the reload.
    pub task: Option<Task<()>>,
    pub edits: Option<Subscription>,
}

impl BlameView {
    pub fn new(repo_path: String, rev: Option<String>) -> Self {
        Self {
            repo_path,
            rev,
            blame: None,
            messages: Rc::default(),
            selected: None,
            generation: 0,
            highlight: None,
            task: None,
            edits: None,
        }
    }

    /// Column width in characters: the date and the longest author name, up to a maximum.
    pub fn width_chars(&self) -> usize {
        let author = self
            .blame
            .as_ref()
            .map_or(MAX_AUTHOR_CHARS / 2, |blame| blame.longest_author())
            .clamp(6, MAX_AUTHOR_CHARS);
        DATE_CHARS + author
    }
}

/// An author name cut to the column, with an ellipsis when it does not fit.
pub fn truncate_author(name: &str, width_chars: usize) -> String {
    let max = width_chars.saturating_sub(DATE_CHARS).max(1);
    if name.chars().count() <= max {
        return name.to_string();
    }
    let mut short: String = name.chars().take(max.saturating_sub(1)).collect();
    short.push('…');
    short
}

/// Renders one group's cell from the group and the editor's line height; the cell is laid
/// out at the group's height.
pub type CellRenderer = Rc<dyn Fn(BlameGroup, Pixels, &mut Window, &mut App) -> AnyElement>;

/// The annotation column. It must come *after* the editor in the element tree, so the
/// editor's layout for this frame is known when the column is prepainted.
pub struct BlameColumn {
    editor: Entity<EditorState>,
    groups: Rc<Vec<BlameGroup>>,
    render: CellRenderer,
    cells: Vec<AnyElement>,
}

impl BlameColumn {
    pub fn new(editor: Entity<EditorState>, groups: Rc<Vec<BlameGroup>>, render: CellRenderer) -> Self {
        Self {
            editor,
            groups,
            render,
            cells: Vec::new(),
        }
    }
}

/// Groups that intersect `visible` (zero-based lines), found by binary search.
pub fn visible_groups(groups: &[BlameGroup], visible: std::ops::Range<usize>) -> &[BlameGroup] {
    let first = groups.partition_point(|g| g.start + g.len <= visible.start);
    let end = groups.partition_point(|g| g.start < visible.end);
    groups.get(first..end.max(first)).unwrap_or_default()
}

impl Element for BlameColumn {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = Style {
            size: size(relative(1.).into(), relative(1.).into()),
            ..Style::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.cells.clear();
        // Where each visible group starts and ends, from the editor's layout of this frame.
        let (placed, line_height): (Vec<(BlameGroup, Pixels, Pixels)>, Pixels) = {
            let state = self.editor.read(cx);
            let (Some(visible), Some(line_height)) = (state.visible_row_range(), state.line_height()) else {
                return;
            };
            let text = state.text();
            let line_count = text.lines_len();
            let top_of = |line: usize| {
                let offset = text.line_start_offset(line.min(line_count.saturating_sub(1)));
                state.range_to_bounds(&(offset..offset)).map(|b| b.top())
            };
            let visible = visible.start..visible.end.min(line_count);
            let placed = visible_groups(&self.groups, visible.clone())
                .iter()
                .filter_map(|group| {
                    let first = group.start.max(visible.start);
                    let last = (group.start + group.len).min(visible.end).checked_sub(1)?;
                    let first_top = top_of(first)?;
                    // Rows above the viewport are laid out at one line each.
                    let top = first_top - line_height * (first - group.start) as f32;
                    let bottom = top_of(last).map_or(first_top + line_height, |t| t + line_height);
                    // A wrapped last line spans more rows: extend to the next line's top.
                    let bottom = top_of(last + 1)
                        .filter(|t| *t > bottom && last + 1 < visible.end)
                        .unwrap_or(bottom);
                    Some((*group, top, bottom))
                })
                .collect();
            (placed, line_height)
        };
        let mask = ContentMask { bounds };
        window.with_content_mask(Some(mask), |window| {
            for (group, top, bottom) in placed {
                let mut cell = div()
                    .w(bounds.size.width)
                    .h((bottom - top).max(px(1.)))
                    .child((self.render)(group, line_height, window, cx))
                    .into_any_element();
                let available = size(
                    AvailableSpace::Definite(bounds.size.width),
                    AvailableSpace::Definite((bottom - top).max(px(1.))),
                );
                cell.layout_as_root(available, window, cx);
                cell.prepaint_at(point(bounds.left(), top), window, cx);
                self.cells.push(cell);
            }
        });
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for cell in &mut self.cells {
                cell.paint(window, cx);
            }
        });
    }
}

impl IntoElement for BlameColumn {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::{BlameGroup, DATE_CHARS, truncate_author, visible_groups};

    fn group(start: usize, len: usize) -> BlameGroup {
        BlameGroup {
            start,
            len,
            commit: Some(start),
        }
    }

    #[test]
    fn finds_visible_groups() {
        let groups = vec![group(0, 3), group(3, 1), group(4, 5), group(9, 2)];
        let starts = |range| {
            visible_groups(&groups, range)
                .iter()
                .map(|g| g.start)
                .collect::<Vec<_>>()
        };
        assert_eq!(starts(0..2), vec![0]);
        assert_eq!(starts(2..5), vec![0, 3, 4]);
        assert_eq!(starts(5..9), vec![4]);
        assert_eq!(starts(9..20), vec![9]);
        assert_eq!(starts(11..20), Vec::<usize>::new());
    }

    #[test]
    fn truncates_long_authors() {
        assert_eq!(truncate_author("Bob", DATE_CHARS + 8), "Bob");
        assert_eq!(truncate_author("Alexandria Ocasio", DATE_CHARS + 8), "Alexand…");
    }
}
