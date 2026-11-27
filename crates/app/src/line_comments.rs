//! ⌘/ over a selection: comment or uncomment every line it touches, JetBrains-style.

use std::ops::Range;

use crate::editor::{join_lines, split_lines};

/// New buffer text and the byte range to keep selected (the toggled lines).
#[derive(Debug, PartialEq, Eq)]
pub struct BlockEdit {
    pub text: String,
    pub selection: Range<usize>,
}

/// The 0-based lines `[first, last]` a byte-range selection touches. A selection that ends at
/// the start of a line (a whole-line selection) does not include that line.
pub fn selected_lines(text: &str, range: Range<usize>) -> (u32, u32) {
    let before = |offset: usize| text.get(..offset.min(text.len())).unwrap_or(text);
    let line_at = |offset: usize| before(offset).matches('\n').count() as u32;
    let first = line_at(range.start);
    let last = line_at(range.end);
    if last > first && before(range.end).ends_with('\n') {
        (first, last - 1)
    } else {
        (first, last)
    }
}

fn indent_len(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// Uncomments the lines if every non-blank one is commented, otherwise comments them all at the
/// block's smallest indent so the prefixes line up. Blank lines are left alone.
pub fn toggle_lines_comment(text: &str, first: u32, last: u32, prefix: &str) -> Option<BlockEdit> {
    let (lines, nl) = split_lines(text);
    let last = (last as usize).min(lines.len().checked_sub(1)?);
    let (before, rest) = lines.split_at_checked(first as usize)?;
    let (block, after) = rest.split_at_checked((last + 1).checked_sub(before.len())?)?;
    let code = || block.iter().filter(|line| !is_blank(line));
    let indent = code().map(|line| indent_len(line)).min()?;
    let uncomment = code().all(|line| line.trim_start_matches([' ', '\t']).starts_with(prefix));

    let toggled: Vec<String> = block
        .iter()
        .map(|&line| {
            if is_blank(line) {
                return line.to_string();
            }
            let (head, body) = line.split_at(if uncomment { indent_len(line) } else { indent });
            match body.strip_prefix(prefix) {
                Some(body) if uncomment => format!("{head}{}", body.strip_prefix(' ').unwrap_or(body)),
                _ => format!("{head}{prefix} {body}"),
            }
        })
        .collect();

    let start: usize = before.iter().map(|line| line.len() + 1).sum();
    let block_len = toggled.join("\n").len();
    let new_lines: Vec<&str> = before
        .iter()
        .copied()
        .chain(toggled.iter().map(String::as_str))
        .chain(after.iter().copied())
        .collect();
    Some(BlockEdit {
        text: join_lines(&new_lines, nl),
        selection: start..start + block_len,
    })
}

#[cfg(test)]
mod tests {
    use super::{selected_lines, toggle_lines_comment};

    #[test]
    fn finds_the_lines_a_selection_touches() {
        let text = "one\ntwo\nthree\n";
        assert_eq!(selected_lines(text, 1..6), (0, 1));
        // Ends right after a newline: the next line is not part of the selection.
        assert_eq!(selected_lines(text, 0..8), (0, 1));
        assert_eq!(selected_lines(text, 4..4), (1, 1));
        assert_eq!(selected_lines(text, 8..100), (2, 2));
    }

    #[test]
    fn comments_a_block_at_its_smallest_indent() {
        let text = "fn a() {\n    x();\n\n  y();\n}\n";
        let edit = toggle_lines_comment(text, 1, 3, "//").unwrap();
        assert_eq!(edit.text, "fn a() {\n  //   x();\n\n  // y();\n}\n");
        assert_eq!(&edit.text[edit.selection.clone()], "  //   x();\n\n  // y();");

        let back = toggle_lines_comment(&edit.text, 1, 3, "//").unwrap();
        assert_eq!(back.text, text);
    }

    #[test]
    fn comments_a_partly_commented_block() {
        let edit = toggle_lines_comment("# a\nb\n", 0, 1, "#").unwrap();
        assert_eq!(edit.text, "# # a\n# b\n");
    }

    #[test]
    fn leaves_blank_blocks_and_out_of_range_lines_alone() {
        assert!(toggle_lines_comment("a\n\n  \nb", 1, 2, "#").is_none());
        assert!(toggle_lines_comment("a\n", 5, 6, "#").is_none());
        let edit = toggle_lines_comment("a\nb", 1, 9, "--").unwrap();
        assert_eq!(edit.text, "a\n-- b");
        assert_eq!(edit.selection, 2..6);
    }
}
