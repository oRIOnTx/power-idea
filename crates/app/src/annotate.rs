//! Git blame annotations ("Annotate"): the per-editor state and the column drawn left of the
//! line numbers, which follows the editor's own line layout (scrolling, folds, soft wrap).

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{EditorState, RangeDecorationCollection, RopeExt as _};
use gpui_kit::prelude::FluentBuilder as _;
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

/// Width of the age bar on the left of each cell.
pub const BAR_WIDTH: f32 = 3.;
/// Everything in a cell besides the text: the bar, the author badge, gaps and padding.
pub const CELL_CHROME: f32 = BAR_WIDTH + 12. + 14. + 6. * 2.;

/// Theme colors a cell uses, read once per render.
pub struct CellPalette {
    pub fg: Hsla,
    pub muted: Hsla,
    pub warm: Hsla,
    pub new: Hsla,
    pub accent: Hsla,
    pub hover: Hsla,
    pub separator: Hsla,
    pub border: Hsla,
    pub popover: Hsla,
    pub mono: SharedString,
    authors: [Hsla; 5],
}

impl CellPalette {
    pub fn new(cx: &App) -> Self {
        let theme = cx.theme();
        Self {
            fg: theme.foreground,
            muted: theme.muted_foreground,
            warm: theme.warning,
            new: theme.success,
            accent: theme.primary,
            hover: theme.list_hover,
            separator: theme.border.opacity(0.4),
            border: theme.border,
            popover: theme.popover_foreground,
            mono: theme.mono_font_family.clone(),
            authors: [
                theme.chart_1,
                theme.chart_2,
                theme.chart_3,
                theme.chart_4,
                theme.chart_5,
            ],
        }
    }

    /// A stable color per author, so one person's lines are recognizable at a glance.
    pub fn author_color(&self, author: &str) -> Hsla {
        self.authors
            .get(author_slot(author, self.authors.len()))
            .copied()
            .unwrap_or(self.accent)
    }
}

/// A stable index in `0..slots` for `author` (FNV-1a; the same across runs, unlike `Hash`).
pub fn author_slot(author: &str, slots: usize) -> usize {
    let hash = author.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    (hash % slots.max(1) as u64) as usize
}

/// Up to two initials: "Serhii Shelest" → "SS", "bob" → "B".
pub fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
}

/// A small round badge with the author's initials in their color.
pub fn initials_badge(author: &str, color: Hsla, line_height: Pixels) -> Div {
    let size = (line_height - px(4.)).clamp(px(12.), px(16.));
    div()
        .size(size)
        .flex_shrink_0()
        .rounded_full()
        .bg(color.opacity(0.22))
        .border_1()
        .border_color(color.opacity(0.55))
        .flex()
        .items_center()
        .justify_center()
        .text_color(color)
        .text_size(size * 0.5)
        .font_weight(FontWeight::BOLD)
        .child(initials(author))
}

/// The hover card of an annotation: who, when, which commit, and the full message.
#[derive(Clone)]
pub struct CommitTooltip {
    author: String,
    mail: String,
    hash: String,
    when: String,
    message: String,
    color: Hsla,
    accent: Hsla,
    muted: Hsla,
    fg: Hsla,
    border: Hsla,
    mono: SharedString,
}

impl CommitTooltip {
    pub fn new(commit: &vcs::BlameCommit, messages: &HashMap<String, String>, palette: &CellPalette) -> Self {
        Self {
            author: commit.author.clone(),
            mail: commit.author_mail.clone(),
            hash: commit.hash.clone(),
            when: vcs::format_date_time(commit.author_time, &commit.author_tz),
            message: messages
                .get(&commit.hash)
                .cloned()
                .unwrap_or_else(|| commit.summary.clone()),
            color: palette.author_color(&commit.author),
            accent: palette.accent,
            muted: palette.muted,
            fg: palette.popover,
            border: palette.border,
            mono: palette.mono.clone(),
        }
    }

    pub fn render(&self) -> AnyElement {
        let (title, body) = match self.message.split_once('\n') {
            Some((title, body)) => (title.to_string(), body.trim().to_string()),
            None => (self.message.clone(), String::new()),
        };
        div()
            .max_w(px(460.))
            .flex()
            .flex_col()
            .gap_1p5()
            .py_0p5()
            .text_xs()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(initials_badge(&self.author, self.color, px(20.)))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(self.fg)
                            .child(self.author.clone()),
                    )
                    .child(div().text_color(self.muted).child(self.mail.clone())),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .font_family(self.mono.clone())
                            .text_color(self.accent)
                            .child(self.hash.clone()),
                    )
                    .child(div().text_color(self.muted).child(self.when.clone())),
            )
            .child(
                div()
                    .pt_1p5()
                    .border_t_1()
                    .border_color(self.border)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(self.fg)
                            .child(title),
                    )
                    .when(!body.is_empty(), |el| {
                        el.child(
                            div()
                                .text_color(self.fg.opacity(0.85))
                                .whitespace_normal()
                                .child(body),
                        )
                    }),
            )
            .into_any_element()
    }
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
    use super::{BlameGroup, DATE_CHARS, author_slot, initials, truncate_author, visible_groups};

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

    #[test]
    fn initials_and_author_colors() {
        assert_eq!(initials("Serhii Shelest"), "SS");
        assert_eq!(initials("bob"), "B");
        assert_eq!(initials("  ann  marie  smith "), "AM");
        assert_eq!(initials(""), "");
        assert_eq!(author_slot("Alice", 5), author_slot("Alice", 5));
        assert!(author_slot("Alice", 5) < 5);
        assert_eq!(author_slot("anyone", 0), 0);
    }
}
