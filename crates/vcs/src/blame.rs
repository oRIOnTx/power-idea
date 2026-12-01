//! `git blame` (JetBrains "Annotate"): porcelain parsing, groups of lines from one commit,
//! keeping annotations on their lines while the buffer is edited, and commit ages.

use std::collections::HashMap;
use std::io::Write as _;
use std::process::Stdio;

use anyhow::{Context as _, Result, bail};

use crate::{Repo, git_command};

/// The hash git uses for lines that are not committed yet.
const UNCOMMITTED: &str = "0000000000000000000000000000000000000000";

/// One commit that lines of the file come from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlameCommit {
    pub hash: String,
    pub author: String,
    /// Without the angle brackets.
    pub author_mail: String,
    /// Seconds since the Unix epoch.
    pub author_time: i64,
    /// Like `+0200`.
    pub author_tz: String,
    pub summary: String,
    /// The file's path in this commit (differs from today's after a rename).
    pub filename: String,
    /// The parent commit and the file's path there, unless the commit added the file.
    pub previous: Option<(String, String)>,
}

impl BlameCommit {
    pub fn is_uncommitted(&self) -> bool {
        self.hash == UNCOMMITTED
    }

    pub fn short_hash(&self) -> &str {
        self.hash.get(..8).unwrap_or(&self.hash)
    }
}

/// Who last changed each line of a file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Blame {
    pub commits: Vec<BlameCommit>,
    /// Per zero-based line, the index into `commits`; `None` for lines edited since the
    /// blame ran (shown as not committed until it runs again).
    pub lines: Vec<Option<usize>>,
    /// Per line, its one-based number in the commit it comes from (0 when unknown).
    pub orig_lines: Vec<usize>,
}

/// Consecutive lines from the same commit; only the first one shows the commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlameGroup {
    pub start: usize,
    pub len: usize,
    pub commit: Option<usize>,
}

impl Blame {
    pub fn commit_at(&self, line: usize) -> Option<&BlameCommit> {
        self.lines
            .get(line)
            .copied()
            .flatten()
            .and_then(|ix| self.commits.get(ix))
    }

    /// Whether `line` is new or edited: not committed, or changed since the blame ran.
    pub fn is_uncommitted(&self, line: usize) -> bool {
        self.commit_at(line).is_none_or(BlameCommit::is_uncommitted)
    }

    /// Runs of lines from one commit. Lines that are not committed form runs of their own,
    /// whether git reported them or they were edited since.
    pub fn groups(&self) -> Vec<BlameGroup> {
        let key = |line: usize| {
            let commit = self.lines.get(line).copied().flatten();
            if self.is_uncommitted(line) { None } else { commit }
        };
        let mut groups: Vec<BlameGroup> = Vec::new();
        for line in 0..self.lines.len() {
            let commit = key(line);
            match groups.last_mut() {
                Some(group) if group.commit == commit => group.len += 1,
                _ => groups.push(BlameGroup {
                    start: line,
                    len: 1,
                    commit,
                }),
            }
        }
        groups
    }

    /// Keeps annotations on their lines after an edit that replaced the lines
    /// `start..=old_end` with `start..=new_end` (zero-based rows of the edit's ends).
    /// The lines the edit touched become uncommitted.
    pub fn apply_edit(&mut self, start: usize, old_end: usize, new_end: usize) {
        if start > self.lines.len() {
            return;
        }
        let old_end = old_end.clamp(start, self.lines.len().saturating_sub(1).max(start));
        let removed = (old_end + 1).min(self.lines.len()).saturating_sub(start);
        let inserted = new_end.saturating_sub(start) + 1;
        self.lines
            .splice(start..start + removed, std::iter::repeat_n(None, inserted));
        if self.orig_lines.len() >= start + removed {
            self.orig_lines
                .splice(start..start + removed, std::iter::repeat_n(0, inserted));
        }
    }

    /// How recent `commit` is among the file's commits: 1.0 for the newest, 0.0 for the oldest.
    pub fn recency(&self, commit: usize) -> f32 {
        let times = self
            .commits
            .iter()
            .filter(|c| !c.is_uncommitted())
            .map(|c| c.author_time);
        let (Some(min), Some(max)) = (times.clone().min(), times.max()) else {
            return 1.0;
        };
        let Some(time) = self.commits.get(commit).map(|c| c.author_time) else {
            return 0.0;
        };
        if max == min {
            return 1.0;
        }
        ((time - min) as f32 / (max - min) as f32).clamp(0.0, 1.0)
    }

    /// The longest author name, in characters, for sizing the column.
    pub fn longest_author(&self) -> usize {
        self.commits
            .iter()
            .filter(|c| !c.is_uncommitted())
            .map(|c| c.author.chars().count())
            .max()
            .unwrap_or(0)
    }
}

/// Parses `git blame --porcelain` output.
pub fn parse_porcelain(output: &str) -> Result<Blame> {
    let mut blame = Blame::default();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut current: Option<usize> = None;
    for line in output.lines() {
        if line.starts_with('\t') {
            // The line's content ends the entry.
            current = None;
            continue;
        }
        let Some(ix) = current else {
            let mut parts = line.split(' ');
            let (Some(hash), Some(orig_line), Some(final_line)) = (parts.next(), parts.next(), parts.next())
            else {
                bail!("unexpected blame line: {line}");
            };
            let final_line: usize = final_line
                .parse()
                .with_context(|| format!("bad line number in: {line}"))?;
            let ix = *index.entry(hash.to_string()).or_insert_with(|| {
                blame.commits.push(BlameCommit {
                    hash: hash.to_string(),
                    ..BlameCommit::default()
                });
                blame.commits.len() - 1
            });
            let slot = final_line.checked_sub(1).context("line numbers start at 1")?;
            if blame.lines.len() <= slot {
                blame.lines.resize(slot + 1, None);
                blame.orig_lines.resize(slot + 1, 0);
            }
            if let Some(entry) = blame.lines.get_mut(slot) {
                *entry = Some(ix);
            }
            if let Some(entry) = blame.orig_lines.get_mut(slot) {
                *entry = orig_line.parse().unwrap_or(0);
            }
            current = Some(ix);
            continue;
        };
        let Some(commit) = blame.commits.get_mut(ix) else {
            continue;
        };
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        match key {
            "author" => commit.author = value.to_string(),
            "author-mail" => {
                commit.author_mail = value.trim_start_matches('<').trim_end_matches('>').to_string();
            }
            "author-time" => commit.author_time = value.parse().unwrap_or_default(),
            "author-tz" => commit.author_tz = value.to_string(),
            "summary" => commit.summary = value.to_string(),
            "filename" => commit.filename = value.to_string(),
            "previous" => {
                commit.previous = value
                    .split_once(' ')
                    .map(|(hash, path)| (hash.to_string(), path.to_string()));
            }
            _ => {}
        }
    }
    Ok(blame)
}

/// `YYYY-MM-DD` of a Unix time shifted by a `+HHMM` / `-HHMM` offset.
pub fn format_date(time: i64, tz: &str) -> String {
    let (days, _) = local_days_and_seconds(time, tz);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// `YYYY-MM-DD HH:MM tz` for tooltips.
pub fn format_date_time(time: i64, tz: &str) -> String {
    let (days, seconds) = local_days_and_seconds(time, tz);
    let (y, m, d) = civil_from_days(days);
    let (h, min) = (seconds / 3600, seconds % 3600 / 60);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02} {tz}")
}

fn local_days_and_seconds(time: i64, tz: &str) -> (i64, i64) {
    let sign = if tz.starts_with('-') { -1 } else { 1 };
    let digits = tz.trim_start_matches(['+', '-']);
    let offset = match (digits.get(..2), digits.get(2..4)) {
        (Some(h), Some(m)) => h.parse::<i64>().unwrap_or(0) * 3600 + m.parse::<i64>().unwrap_or(0) * 60,
        _ => 0,
    };
    let local = time + sign * offset;
    (local.div_euclid(86_400), local.rem_euclid(86_400))
}

/// Howard Hinnant's days → civil date.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

impl Repo {
    /// Blame of `path` (repo-relative) at `rev`, or of the working tree when `rev` is `None`;
    /// `contents` blames an editor's unsaved text instead of the file on disk.
    pub fn blame(&self, path: &str, rev: Option<&str>, contents: Option<&str>) -> Result<Blame> {
        let mut args = vec!["blame", "--porcelain", "-M"];
        if contents.is_some() {
            args.extend(["--contents", "-"]);
        }
        if let Some(rev) = rev {
            args.push(rev);
        }
        args.extend(["--", path]);
        let output = self.run_with_input(&args, contents.unwrap_or_default())?;
        parse_porcelain(&output)
    }

    /// The text of `path` (repo-relative) at `rev`.
    pub fn file_at(&self, rev: &str, path: &str) -> Result<String> {
        self.run(&["show", &format!("{rev}:{path}")])
    }

    /// Full commit messages of `hashes`, by hash.
    pub fn commit_messages(&self, hashes: &[&str]) -> Result<HashMap<String, String>> {
        if hashes.is_empty() {
            return Ok(HashMap::new());
        }
        let input = hashes.join("\n") + "\n";
        let output = self.run_with_input(
            &["log", "--no-walk=unsorted", "--stdin", "--format=%H%x1f%B%x1e"],
            &input,
        )?;
        Ok(output
            .split('\x1e')
            .filter_map(|entry| {
                let (hash, message) = entry.trim_start_matches('\n').split_once('\x1f')?;
                Some((hash.to_string(), message.trim_end().to_string()))
            })
            .collect())
    }

    fn run_with_input(&self, args: &[&str], input: &str) -> Result<String> {
        let mut child = git_command(&self.root)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("running git {}", args.join(" ")))?;
        let mut stdin = child.stdin.take().context("git stdin")?;
        let input = input.to_string();
        // A writer thread, so a large input cannot deadlock against a full stdout pipe.
        let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        let output = child.wait_with_output()?;
        let _ = writer.join();
        crate::check(output, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TempRepo;

    const PORCELAIN: &str = "\
1111111111111111111111111111111111111111 1 1 2
author Alice
author-mail <alice@example.com>
author-time 1764000000
author-tz +0200
committer Alice
committer-mail <alice@example.com>
committer-time 1764000000
committer-tz +0200
summary First commit
boundary
filename old.txt
\tline one
1111111111111111111111111111111111111111 2 2
\tline two
2222222222222222222222222222222222222222 3 3 1
author Bob
author-mail <bob@example.com>
author-time 1764600000
author-tz -0500
summary Second
previous 1111111111111111111111111111111111111111 old.txt
filename new.txt
\tline three
0000000000000000000000000000000000000000 4 4 1
author Not Committed Yet
author-mail <not.committed.yet>
author-time 1764700000
author-tz +0000
summary Version of new.txt from new.txt
filename new.txt
\tline four
";

    #[test]
    fn parses_porcelain() {
        let blame = parse_porcelain(PORCELAIN).unwrap();
        assert_eq!(blame.commits.len(), 3);
        assert_eq!(blame.lines, vec![Some(0), Some(0), Some(1), Some(2)]);
        assert_eq!(blame.orig_lines, vec![1, 2, 3, 4]);
        let alice = &blame.commits[0];
        assert_eq!(alice.author, "Alice");
        assert_eq!(alice.author_mail, "alice@example.com");
        assert_eq!(alice.author_time, 1_764_000_000);
        assert_eq!(alice.filename, "old.txt");
        assert_eq!(alice.previous, None);
        let bob = &blame.commits[1];
        assert_eq!(bob.summary, "Second");
        assert_eq!(bob.previous, Some(("1".repeat(40), "old.txt".into())));
        assert!(blame.is_uncommitted(3));
        assert!(!blame.is_uncommitted(2));
        assert_eq!(bob.short_hash(), "22222222");
    }

    #[test]
    fn groups_collapse_consecutive_lines() {
        let blame = Blame {
            commits: parse_porcelain(PORCELAIN).unwrap().commits,
            lines: vec![Some(0), Some(0), Some(1), Some(0), None, Some(2), Some(1)],
            orig_lines: Vec::new(),
        };
        let groups: Vec<_> = blame
            .groups()
            .iter()
            .map(|g| (g.start, g.len, g.commit))
            .collect();
        // The edited line (None) and the uncommitted one (commit 2) form one run.
        assert_eq!(
            groups,
            vec![
                (0, 2, Some(0)),
                (2, 1, Some(1)),
                (3, 1, Some(0)),
                (4, 2, None),
                (6, 1, Some(1))
            ]
        );
        assert!(Blame::default().groups().is_empty());
    }

    #[test]
    fn edits_shift_and_mark_lines() {
        let base = Blame {
            commits: Vec::new(),
            lines: (0..5).map(Some).collect(),
            orig_lines: (1..=5).collect(),
        };
        // Two lines inserted after line 1 (Enter twice at its end): rows 1..=3 are touched.
        let mut blame = base.clone();
        blame.apply_edit(1, 1, 3);
        assert_eq!(
            blame.lines,
            vec![Some(0), None, None, None, Some(2), Some(3), Some(4)]
        );
        assert_eq!(blame.orig_lines, vec![1, 0, 0, 0, 3, 4, 5]);
        // Lines 1..=3 deleted (joined into line 1).
        let mut blame = base.clone();
        blame.apply_edit(1, 3, 1);
        assert_eq!(blame.lines, vec![Some(0), None, Some(4)]);
        // A change within one line.
        let mut blame = base.clone();
        blame.apply_edit(2, 2, 2);
        assert_eq!(blame.lines, vec![Some(0), Some(1), None, Some(3), Some(4)]);
        // Typing past the end of the file.
        let mut blame = base.clone();
        blame.apply_edit(4, 4, 5);
        assert_eq!(blame.lines, vec![Some(0), Some(1), Some(2), Some(3), None, None]);
        // An edit beyond the known lines is ignored.
        let mut blame = base;
        blame.apply_edit(9, 9, 9);
        assert_eq!(blame.lines.len(), 5);
    }

    #[test]
    fn recency_and_dates() {
        let blame = parse_porcelain(PORCELAIN).unwrap();
        assert!((blame.recency(0) - 0.0).abs() < f32::EPSILON);
        assert!((blame.recency(1) - 1.0).abs() < f32::EPSILON);
        assert_eq!(blame.longest_author(), 5);
        assert_eq!(format_date(1_764_000_000, "+0200"), "2025-11-24");
        assert_eq!(format_date(0, "-0100"), "1969-12-31");
        assert_eq!(format_date_time(1_764_000_000, "+0200"), "2025-11-24 18:00 +0200");
    }

    #[test]
    fn blames_a_real_repository() {
        let repo = TempRepo::new();
        repo.commit_file("a.txt", "one\ntwo\n", "first\n\nbody line");
        repo.commit_file("a.txt", "one\nTWO\nthree\n", "second");
        let blame = repo.0.blame("a.txt", None, None).unwrap();
        assert_eq!(blame.lines.len(), 3);
        let first = blame.commit_at(0).unwrap();
        let second = blame.commit_at(1).unwrap();
        assert_eq!(first.summary, "first");
        assert_eq!(second.summary, "second");
        assert_eq!(blame.groups().len(), 2);

        // Unsaved text: the edited line is not committed yet.
        let unsaved = repo
            .0
            .blame("a.txt", None, Some("one\nTWO\nthree\nfour\n"))
            .unwrap();
        assert!(unsaved.is_uncommitted(3));
        assert!(!unsaved.is_uncommitted(0));

        // The previous revision of line 1, and full messages.
        let (parent, path) = second.previous.clone().unwrap();
        let old = repo.0.blame(&path, Some(&parent), None).unwrap();
        assert_eq!(old.lines.len(), 2);
        assert_eq!(repo.0.file_at(&parent, &path).unwrap(), "one\ntwo\n");
        let messages = repo.0.commit_messages(&[first.hash.as_str()]).unwrap();
        assert_eq!(messages[&first.hash], "first\n\nbody line");
    }

    #[test]
    fn follows_a_rename() {
        let repo = TempRepo::new();
        repo.commit_file("old.txt", "kept line\n", "add");
        repo.0.run(&["mv", "old.txt", "new.txt"]).unwrap();
        repo.0.run(&["commit", "-q", "-m", "rename"]).unwrap();
        let blame = repo.0.blame("new.txt", None, None).unwrap();
        let commit = blame.commit_at(0).unwrap();
        assert_eq!(commit.summary, "add");
        assert_eq!(commit.filename, "old.txt");
    }
}
