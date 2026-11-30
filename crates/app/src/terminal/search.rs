//! Find in the terminal (⌘F): a literal, smart-case search over the screen and scrollback with
//! every visible match highlighted and the current one scrolled into view.

use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point as GridPoint, Side};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex};
use gpui_kit::*;

use super::{CloseFind, Find, FindNext, FindPrevious, TerminalView};
use crate::style;

pub const FIND_CONTEXT: &str = "TerminalFind";
/// Counting stops here so a pattern like `e` in a huge scrollback stays cheap.
const MAX_COUNTED: usize = 9_999;
/// Lines above the viewport searched for highlights, so a match wrapped into view is still found.
const HIGHLIGHT_MARGIN: i32 = 20;

pub(super) struct FindBar {
    input: Entity<InputState>,
    regex: Option<RegexSearch>,
    /// The match the view is on.
    current: Option<Match>,
    /// 1-based position of `current` and the number of matches.
    position: Option<(usize, usize)>,
    _subscription: Subscription,
}

impl FindBar {
    /// Matches to paint over the visible rows, in grid order.
    pub(super) fn visible_matches<T>(&mut self, term: &Term<T>) -> (Vec<Match>, Option<Match>) {
        let Some(regex) = self.regex.as_mut() else {
            return (Vec::new(), None);
        };
        (visible_matches(term, regex), self.current.clone())
    }
}

impl TerminalView {
    pub(super) fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self
            .term
            .lock()
            .selection_to_string()
            .filter(|text| !text.trim().is_empty() && !text.contains('\n'));
        let input = match &self.find {
            Some(bar) => bar.input.clone(),
            None => self.open_find_bar(window, cx),
        };
        input.update(cx, |input, cx| {
            if let Some(text) = selected {
                input.set_value(text, window, cx);
            }
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn open_find_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                this.update_query(cx);
            } else if let InputEvent::PressEnter { shift, .. } = event {
                this.step_match(!*shift, cx);
            }
        });
        self.find = Some(FindBar {
            input: input.clone(),
            regex: None,
            current: None,
            position: None,
            _subscription: subscription,
        });
        input
    }

    pub(super) fn close_find(&mut self, _: &CloseFind, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    pub(super) fn find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step_match(true, cx);
    }

    pub(super) fn find_previous(&mut self, _: &FindPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.step_match(false, cx);
    }

    /// A new query starts at the newest match, the one nearest the prompt.
    fn update_query(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = self.find.as_mut() else {
            return;
        };
        let query = bar.input.read(cx).value();
        bar.regex = (!query.is_empty())
            .then(|| RegexSearch::new(&literal_pattern(&query)).ok())
            .flatten();
        bar.current = None;
        if let Some(regex) = bar.regex.as_mut() {
            let mut term = self.term.lock();
            bar.current = newest(&term, regex);
            if let Some(found) = &bar.current {
                term.scroll_to_point(*found.start());
            }
        }
        self.refresh_position();
        cx.notify();
    }

    /// `older` moves up the output (toward the scrollback), as Enter does in JetBrains terminals.
    fn step_match(&mut self, older: bool, cx: &mut Context<Self>) {
        let Some(bar) = self.find.as_mut() else {
            return;
        };
        let Some(regex) = bar.regex.as_mut() else {
            return;
        };
        let mut term = self.term.lock();
        let next = if let Some(current) = &bar.current {
            step(&term, regex, current, older)
        } else {
            newest(&term, regex)
        };
        if let Some(found) = &next {
            term.scroll_to_point(*found.start());
        }
        bar.current = next;
        drop(term);
        self.refresh_position();
        cx.notify();
    }

    fn refresh_position(&mut self) {
        let Some(bar) = self.find.as_mut() else {
            return;
        };
        bar.position = match (bar.regex.as_mut(), &bar.current) {
            (Some(regex), Some(current)) => Some(position(&self.term.lock(), regex, current)),
            _ => None,
        };
    }

    pub(super) fn render_find_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let bar = self.find.as_ref()?;
        let theme = cx.theme();
        let has_query = !bar.input.read(cx).value().is_empty();
        let status = match bar.position {
            Some((ix, total)) if total >= MAX_COUNTED => format!("{ix}/{MAX_COUNTED}+"),
            Some((ix, total)) => format!("{ix}/{total}"),
            None if has_query => "No matches".into(),
            None => String::new(),
        };
        let status_color = if has_query && bar.position.is_none() {
            theme.danger
        } else {
            theme.muted_foreground
        };
        Some(
            h_flex()
                .key_context(FIND_CONTEXT)
                .on_action(cx.listener(Self::find))
                .on_action(cx.listener(Self::find_next))
                .on_action(cx.listener(Self::find_previous))
                .on_action(cx.listener(Self::close_find))
                .absolute()
                .top_1()
                .right_4()
                .gap_1()
                .p_1()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .shadow_md()
                .child(
                    div()
                        .w(px(220.))
                        .child(Input::new(&bar.input).xsmall().cleanable(true)),
                )
                .child(
                    div()
                        .min_w(px(64.))
                        .text_xs()
                        .whitespace_nowrap()
                        .text_color(status_color)
                        .child(status),
                )
                .child(
                    style::icon_button(
                        "find-older",
                        IconName::ChevronUp,
                        "Next Occurrence, older (Enter, ⌘G)",
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step_match(true, cx))),
                )
                .child(
                    style::icon_button(
                        "find-newer",
                        IconName::ChevronDown,
                        "Previous Occurrence, newer (⇧Enter, ⇧⌘G)",
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.step_match(false, cx))),
                )
                .child(
                    style::icon_button("find-close", IconName::Close, "Close (Esc)")
                        .on_click(cx.listener(|this, _, window, cx| this.close_find(&CloseFind, window, cx))),
                ),
        )
    }
}

/// The query as a regex that matches it literally.
fn literal_pattern(query: &str) -> String {
    let mut pattern = String::with_capacity(query.len());
    for ch in query.chars() {
        if r"\.+*?()|[]{}^$#&-~".contains(ch) {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern
}

/// The match nearest the bottom of the output.
fn newest<T>(term: &Term<T>, regex: &mut RegexSearch) -> Option<Match> {
    let bottom = GridPoint::new(term.bottommost_line(), term.last_column());
    term.search_next(regex, bottom, Direction::Left, Side::Left, None)
}

/// The match after `current`, wrapping around the buffer.
fn step<T>(term: &Term<T>, regex: &mut RegexSearch, current: &Match, older: bool) -> Option<Match> {
    if older {
        let origin = current.start().sub(term, Boundary::None, 1);
        term.search_next(regex, origin, Direction::Left, Side::Left, None)
    } else {
        let origin = current.end().add(term, Boundary::None, 1);
        term.search_next(regex, origin, Direction::Right, Side::Left, None)
    }
}

/// 1-based index of `current` among all matches, and their count (capped at `MAX_COUNTED`).
fn position<T>(term: &Term<T>, regex: &mut RegexSearch, current: &Match) -> (usize, usize) {
    let start = GridPoint::new(term.topmost_line(), Column(0));
    let end = GridPoint::new(term.bottommost_line(), term.last_column());
    let mut index = 0;
    let mut total = 0;
    for found in RegexIter::new(start, end, Direction::Right, term, regex).take(MAX_COUNTED) {
        total += 1;
        if found == *current {
            index = total;
        }
    }
    (index, total)
}

fn visible_matches<T>(term: &Term<T>, regex: &mut RegexSearch) -> Vec<Match> {
    let offset = term.grid().display_offset() as i32;
    let top = Line(-offset - HIGHLIGHT_MARGIN).max(term.topmost_line());
    let bottom = Line(term.screen_lines() as i32 - 1 - offset);
    let start = GridPoint::new(top, Column(0));
    let end = GridPoint::new(bottom, term.last_column());
    RegexIter::new(start, end, Direction::Right, term, regex)
        .filter(|found| found.end().line >= Line(-offset))
        .collect()
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::index::{Column, Line, Point as GridPoint};
    use alacritty_terminal::term::search::RegexSearch;
    use alacritty_terminal::term::test::TermSize;
    use alacritty_terminal::term::{Config, Term};
    use alacritty_terminal::vte::ansi::Processor;

    use super::{literal_pattern, newest, position, step, visible_matches};

    fn term(output: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &TermSize::new(20, 4), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, output.replace('\n', "\r\n").as_bytes());
        term
    }

    fn regex(query: &str) -> RegexSearch {
        RegexSearch::new(&literal_pattern(query)).expect("valid pattern")
    }

    #[test]
    fn escapes_regex_syntax() {
        assert_eq!(literal_pattern("a.b(c)*"), r"a\.b\(c\)\*");
        let term = term("axb\na.b\n");
        let mut regex = regex("a.b");
        let found = newest(&term, &mut regex).expect("match");
        assert_eq!(*found.start(), GridPoint::new(Line(1), Column(0)));
    }

    #[test]
    fn steps_through_scrollback_and_wraps() {
        // Six lines in a four-line screen: two of them are in the scrollback.
        let term = term("err 1\nok\nerr 2\nok\nok\nerr 3");
        let mut regex = regex("err");
        let third = newest(&term, &mut regex).expect("newest");
        assert_eq!(position(&term, &mut regex, &third), (3, 3));

        let second = step(&term, &mut regex, &third, true).expect("older");
        let first = step(&term, &mut regex, &second, true).expect("oldest");
        assert!(
            first.start().line < Line(0),
            "the first match is in the scrollback"
        );
        assert_eq!(position(&term, &mut regex, &first), (1, 3));
        assert_eq!(step(&term, &mut regex, &first, true), Some(third.clone()));
        assert_eq!(step(&term, &mut regex, &third, false), Some(first));
    }

    #[test]
    fn smart_case() {
        let term = term("Error\nerror");
        assert_eq!(
            position(
                &term,
                &mut regex("error"),
                &newest(&term, &mut regex("error")).unwrap()
            )
            .1,
            2
        );
        let mut upper = regex("Error");
        let found = newest(&term, &mut upper).expect("match");
        assert_eq!(position(&term, &mut upper, &found), (1, 1));
    }

    #[test]
    fn highlights_only_visible_rows() {
        let term = term("hit\nhit\nx\nx\nhit");
        let found = visible_matches(&term, &mut regex("hit"));
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.iter().all(|m| m.start().line >= Line(0)));
    }
}
