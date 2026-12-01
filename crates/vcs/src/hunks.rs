//! Change blocks of a unified diff and reverting one of them in the working-tree text.
//!
//! A git hunk merges changes closer than its context; like JetBrains, the UI reverts each
//! contiguous run of removed/added lines on its own, so hunks are split into blocks here.

use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context as _, Result};

use crate::{ChangeKind, FileChange, Repo, check, git_command};

/// A contiguous run of removed and/or added lines of one `@@` hunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeBlock {
    /// Zero-based index of the first original line (or where the added lines were inserted).
    pub old_index: usize,
    /// Original lines, without line terminators.
    pub old_lines: Vec<String>,
    /// Zero-based index of the first working-tree line (or where the removed lines were).
    pub new_index: usize,
    /// Working-tree lines, without line terminators.
    pub new_lines: Vec<String>,
    /// The original side ends here without a trailing newline.
    pub old_no_newline: bool,
    /// Up to three unchanged lines before and after the block, to find it in edited text.
    pub before: Vec<String>,
    pub after: Vec<String>,
}

impl ChangeBlock {
    /// One-based line where the block starts on the side that has lines, for gutter markers:
    /// the working tree for added or modified lines, the original for pure deletions.
    pub fn anchor(&self) -> (bool, usize) {
        if self.new_lines.is_empty() {
            (false, self.old_index + 1)
        } else {
            (true, self.new_index + 1)
        }
    }
}

const CONTEXT: usize = 3;

/// Splits every hunk of a single-file unified `patch` into change blocks, in file order.
pub fn change_blocks(patch: &str) -> Vec<ChangeBlock> {
    let mut blocks = Vec::new();
    // Only `\n` ends a line: a `\r` stays part of the text, so CRLF files keep their endings.
    let mut lines = patch
        .split_inclusive('\n')
        .map(|line| line.strip_suffix('\n').unwrap_or(line))
        .peekable();
    while let Some(line) = lines.next() {
        let Some((old_start, new_start)) = parse_hunk_header(line) else {
            continue;
        };
        let mut body = Vec::new();
        while let Some(next) = lines.peek() {
            if next.starts_with("@@") || next.starts_with("diff ") {
                break;
            }
            body.push(lines.next().unwrap_or_default());
        }
        split_hunk(&body, old_start, new_start, &mut blocks);
    }
    blocks
}

/// `@@ -a[,b] +c[,d] @@` → zero-based indexes of the first old and new line of the hunk.
fn parse_hunk_header(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    Some((range_index(old)?, range_index(new)?))
}

/// A range `start[,count]`: an empty range names the line *before* it, so it starts at `start`.
fn range_index(range: &str) -> Option<usize> {
    let (start, count) = match range.split_once(',') {
        Some((start, count)) => (start.parse::<usize>().ok()?, count.parse::<usize>().ok()?),
        None => (range.parse::<usize>().ok()?, 1),
    };
    Some(if count == 0 {
        start
    } else {
        start.saturating_sub(1)
    })
}

fn split_hunk(body: &[&str], mut old_ix: usize, mut new_ix: usize, blocks: &mut Vec<ChangeBlock>) {
    let mut context: Vec<String> = Vec::new();
    let mut current: Option<ChangeBlock> = None;
    let mut last_old_in_block = false;
    for line in body {
        if line.starts_with('\\') {
            if last_old_in_block && let Some(block) = current.as_mut() {
                block.old_no_newline = true;
            }
            continue;
        }
        let (tag, text) = line.split_at(line.len().min(1));
        match tag {
            "-" | "+" => {
                let block = current.get_or_insert_with(|| ChangeBlock {
                    old_index: old_ix,
                    old_lines: Vec::new(),
                    new_index: new_ix,
                    new_lines: Vec::new(),
                    old_no_newline: false,
                    // Only the unchanged lines right before the block, not an earlier block's.
                    before: tail(&std::mem::take(&mut context)),
                    after: Vec::new(),
                });
                if tag == "-" {
                    block.old_lines.push(text.to_string());
                    old_ix += 1;
                } else {
                    block.new_lines.push(text.to_string());
                    new_ix += 1;
                }
                last_old_in_block = tag == "-";
            }
            _ => {
                if let Some(block) = current.take() {
                    blocks.push(block);
                }
                last_old_in_block = false;
                if let Some(prev) = blocks.last_mut()
                    && prev.after.len() < CONTEXT
                    && prev_follows(prev, old_ix)
                {
                    prev.after.push(text.to_string());
                }
                context.push(text.to_string());
                old_ix += 1;
                new_ix += 1;
            }
        }
    }
    if let Some(block) = current {
        blocks.push(block);
    }
}

/// Whether the context line at `old_ix` still belongs to the lines right after `block`.
fn prev_follows(block: &ChangeBlock, old_ix: usize) -> bool {
    old_ix == block.old_index + block.old_lines.len() + block.after.len()
}

fn tail(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .skip(lines.len().saturating_sub(CONTEXT))
        .cloned()
        .collect()
}

/// `text` with `block` reverted to its original lines, or `None` when the block cannot be found.
///
/// The block is looked up at its index first; if the text was edited since the diff, the
/// nearest place where its lines and surrounding context still match is used instead.
pub fn revert_block(text: &str, block: &ChangeBlock) -> Option<String> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let at = locate(&lines, block)?;
    let end = at + block.new_lines.len();
    let at_eof = end == lines.len();
    let mut out = String::with_capacity(text.len());
    for line in lines.iter().take(at) {
        out.push_str(line);
    }
    let count = block.old_lines.len();
    for (ix, line) in block.old_lines.iter().enumerate() {
        out.push_str(line);
        let last = ix + 1 == count;
        // The original's missing final newline only matters when the block ends the file.
        if !(last && block.old_no_newline && at_eof) {
            out.push('\n');
        }
    }
    for line in lines.iter().skip(end) {
        out.push_str(line);
    }
    Some(out)
}

fn locate(lines: &[&str], block: &ChangeBlock) -> Option<usize> {
    let fits = |at: usize| matches_at(lines, block, at);
    if fits(block.new_index) {
        return Some(block.new_index);
    }
    // Search outwards from the expected index for the nearest match.
    let max = lines.len();
    (1..=max).find_map(|delta| {
        let down = block.new_index + delta;
        let up = block.new_index.checked_sub(delta);
        if down <= max && fits(down) {
            Some(down)
        } else {
            up.filter(|&up| fits(up))
        }
    })
}

fn matches_at(lines: &[&str], block: &ChangeBlock, at: usize) -> bool {
    let (Some(start), Some(middle), Some(after)) = (
        at.checked_sub(block.before.len()),
        lines.get(at..at + block.new_lines.len()),
        lines.get(at + block.new_lines.len()..),
    ) else {
        return false;
    };
    let same = |expected: &[String], actual: &[&str]| {
        expected.len() == actual.len()
            && expected
                .iter()
                .zip(actual)
                .all(|(e, l)| l.strip_suffix('\n').unwrap_or(l) == e)
    };
    let after = after.get(..block.after.len()).unwrap_or(after);
    same(&block.new_lines, middle)
        && lines
            .get(start..at)
            .is_some_and(|before| same(&block.before, before))
        && same(&block.after, after)
}

impl Repo {
    /// Unified diff of `change` between HEAD and `text` (an editor's unsaved contents), with
    /// the same file headers as [`Repo::diff_file`].
    pub fn diff_file_with_text(&self, change: &FileChange, text: &str) -> Result<String> {
        static N: AtomicUsize = AtomicUsize::new(0);
        let original = self.original_text(change);
        let dir = std::env::temp_dir().join(format!(
            "power-idea-diff-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).context("creating a temporary directory")?;
        let result = (|| {
            std::fs::write(dir.join("old"), original)?;
            std::fs::write(dir.join("new"), text)?;
            let args = [
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-index",
                "--",
                "old",
                "new",
            ];
            let output = git_command(&dir).args(args).output()?;
            // `--no-index` exits with 1 when the files differ.
            if output.status.code() == Some(1) {
                return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
            }
            check(output, &args)
        })();
        let _ = std::fs::remove_dir_all(&dir);
        let old_path = change.orig_path.as_deref().unwrap_or(&change.path);
        Ok(rename_headers(&result?, old_path, &change.path))
    }

    /// The file as committed (or staged, before the first commit); empty when it is new.
    fn original_text(&self, change: &FileChange) -> String {
        if change.kind == ChangeKind::Untracked {
            return String::new();
        }
        let path = change.orig_path.as_deref().unwrap_or(&change.path);
        let spec = if self.has_head() {
            format!("HEAD:{path}")
        } else {
            format!(":{path}")
        };
        self.run(&["show", &spec]).unwrap_or_default()
    }
}

/// Replaces the temporary `old`/`new` names in the headers (before the first hunk).
fn rename_headers(patch: &str, old: &str, new: &str) -> String {
    let mut out = String::with_capacity(patch.len());
    let mut in_body = false;
    for line in patch.split_inclusive('\n') {
        in_body |= line.starts_with("@@");
        if in_body {
            out.push_str(line);
        } else {
            out.push_str(
                &line
                    .replace("a/old", &format!("a/{old}"))
                    .replace("b/new", &format!("b/{new}")),
            );
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// The real `git diff --no-index` of two texts, so the tests cover git's own output.
    fn git_diff(old: &str, new: &str) -> String {
        let repo = crate::testing::TempRepo::new();
        let dir = repo.0.root();
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, old).unwrap();
        std::fs::write(&b, new).unwrap();
        let out = Command::new("git")
            .args(["diff", "--no-color", "--no-ext-diff", "--no-index", "--"])
            .arg(&a)
            .arg(&b)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    }

    /// Reverting each block alone gives the new text with only that block undone, and
    /// reverting all of them (re-diffing after each, like the UI) gives the original back.
    fn check(old: &str, new: &str, expected_blocks: usize) {
        let blocks = change_blocks(&git_diff(old, new));
        assert_eq!(blocks.len(), expected_blocks, "{blocks:#?}");
        let mut text = new.to_string();
        while let Some(block) = change_blocks(&git_diff(old, &text)).into_iter().next() {
            let reverted = revert_block(&text, &block).unwrap();
            assert_ne!(reverted, text, "no progress on {block:#?}");
            text = reverted;
        }
        assert_eq!(text, old);
    }

    fn revert_nth(old: &str, new: &str, n: usize) -> String {
        let blocks = change_blocks(&git_diff(old, new));
        revert_block(new, &blocks[n]).unwrap()
    }

    #[test]
    fn pure_add() {
        let (old, new) = ("a\nb\nc\n", "a\nb\nX\nY\nc\n");
        check(old, new, 1);
        assert_eq!(revert_nth(old, new, 0), old);
        let block = &change_blocks(&git_diff(old, new))[0];
        assert_eq!((block.old_index, block.new_index), (2, 2));
        assert_eq!(block.anchor(), (true, 3));
    }

    #[test]
    fn pure_delete() {
        let (old, new) = ("a\nb\nc\nd\n", "a\nd\n");
        check(old, new, 1);
        assert_eq!(revert_nth(old, new, 0), old);
        assert_eq!(change_blocks(&git_diff(old, new))[0].anchor(), (false, 2));
    }

    #[test]
    fn modify() {
        let (old, new) = ("a\nb\nc\n", "a\nB\nB2\nc\n");
        check(old, new, 1);
        assert_eq!(revert_nth(old, new, 0), old);
    }

    #[test]
    fn adjacent_blocks_in_one_hunk_revert_separately() {
        let old = "1\n2\n3\n4\n5\n";
        let new = "1\nX\n3\nY\n5\n";
        let patch = git_diff(old, new);
        assert_eq!(patch.matches("@@ -").count(), 1, "git merges them into one hunk");
        check(old, new, 2);
        assert_eq!(revert_nth(old, new, 0), "1\n2\n3\nY\n5\n");
        assert_eq!(revert_nth(old, new, 1), "1\nX\n3\n4\n5\n");
    }

    #[test]
    fn start_and_end_of_file() {
        check("a\nb\nc\n", "X\nb\nY\n", 2);
        assert_eq!(revert_nth("a\nb\nc\n", "X\nb\nY\n", 0), "a\nb\nY\n");
        assert_eq!(revert_nth("a\nb\nc\n", "X\nb\nY\n", 1), "X\nb\nc\n");
        check("a\nb\n", "a\nb\nc\n", 1);
        check("a\nb\nc\n", "b\nc\n", 1);
        check("a\nb\nc\n", "a\nb\n", 1);
        check("a\n", "", 1);
        check("", "a\nb\n", 1);
    }

    #[test]
    fn no_trailing_newline() {
        // Newline added / removed at the end.
        check("a\nb", "a\nb\n", 1);
        check("a\nb\n", "a\nb", 1);
        // Last line changed; neither side ends with a newline.
        check("a\nb", "a\nc", 1);
        assert_eq!(revert_nth("a\nb", "a\nc", 0), "a\nb");
        // Lines appended to a file without a final newline, and removed from one.
        check("a\nb", "a\nb\nc\n", 1);
        check("a\nb\nc", "a\n", 1);
        check("a\nb\n", "a\nb\nc", 1);
        // Two blocks, the last one at an end without a newline.
        check("1\n2\n3\n4\n5", "X\n2\n3\n4\nY", 2);
        assert_eq!(revert_nth("1\n2\n3\n4\n5", "X\n2\n3\n4\nY", 1), "X\n2\n3\n4\n5");
    }

    #[test]
    fn keeps_crlf_line_endings() {
        check("a\r\nb\r\nc\r\n", "a\r\nX\r\nc\r\n", 1);
    }

    #[test]
    fn finds_the_block_in_edited_text() {
        let (old, new) = ("a\nb\nc\nd\ne\n", "a\nb\nX\nd\ne\n");
        let block = change_blocks(&git_diff(old, new)).remove(0);
        let edited = "new 1\nnew 2\na\nb\nX\nd\ne\n";
        assert_eq!(
            revert_block(edited, &block).unwrap(),
            "new 1\nnew 2\na\nb\nc\nd\ne\n"
        );
        assert!(revert_block("a\nb\nZ\nd\ne\n", &block).is_none());
    }

    #[test]
    fn parses_headers() {
        assert_eq!(parse_hunk_header("@@ -1,3 +1,4 @@ fn x"), Some((0, 0)));
        assert_eq!(parse_hunk_header("@@ -5,0 +6,2 @@"), Some((5, 5)));
        assert_eq!(parse_hunk_header("@@ -0,0 +1 @@"), Some((0, 0)));
        assert_eq!(parse_hunk_header("not a hunk"), None);
    }

    #[test]
    fn diffs_unsaved_text_against_head() {
        let repo = crate::testing::TempRepo::new();
        repo.commit_file("src/a.txt", "1\n2\n3\n", "init");
        let change = FileChange {
            path: "src/a.txt".into(),
            orig_path: None,
            kind: ChangeKind::Modified,
            staged: false,
        };
        let patch = repo.0.diff_file_with_text(&change, "1\nX\n3\n").unwrap();
        assert!(patch.contains("--- a/src/a.txt\n+++ b/src/a.txt\n"), "{patch}");
        let blocks = change_blocks(&patch);
        assert_eq!(blocks.len(), 1);
        assert_eq!(revert_block("1\nX\n3\n", &blocks[0]).unwrap(), "1\n2\n3\n");
        assert!(
            repo.0
                .diff_file_with_text(&change, "1\n2\n3\n")
                .unwrap()
                .is_empty()
        );
    }
}
