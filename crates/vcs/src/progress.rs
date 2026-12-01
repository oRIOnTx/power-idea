//! Runs a long git command (push) while reporting its stderr line by line:
//! hook output and `Writing objects: 45%` become a live status in the UI.

use std::io::{BufReader, Read};
use std::process::Stdio;

use anyhow::{Context as _, Result, bail};

use crate::{Repo, git_command};

/// One cleaned-up progress line of a running git command.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GitProgress {
    pub line: String,
    /// Percent of the current transfer phase (`Writing objects: 45%`), if any.
    pub percent: Option<f32>,
}

impl GitProgress {
    /// Parses a raw stderr line; `None` for blank and decoration-only lines.
    pub fn parse(raw: &str) -> Option<Self> {
        let line = strip_ansi(raw);
        let line = line.trim();
        if !line.chars().any(char::is_alphanumeric) {
            return None;
        }
        let line = line
            .trim_start_matches(['│', '┃', '╭', '╰', '─', ' '])
            .trim()
            .to_string();
        Some(Self {
            percent: transfer_percent(&line),
            line,
        })
    }
}

/// `Writing objects:  45% (5/11)` → 45.
fn transfer_percent(line: &str) -> Option<f32> {
    let (_, rest) = line.split_once(": ")?;
    let (number, _) = rest.trim_start().split_once('%')?;
    number.trim().parse().ok()
}

fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        // CSI sequence: ESC [ params final-byte (`@`..=`~`).
        if chars.next() == Some('[') {
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        }
    }
    out
}

impl Repo {
    /// Runs git like `run`, calling `progress` for every stderr line (git and hooks
    /// write progress there, split by `\r` or `\n`) as it arrives.
    pub(crate) fn run_with_progress(&self, args: &[&str], progress: &dyn Fn(GitProgress)) -> Result<String> {
        let mut child = git_command(self.root())
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("running git {}", args.join(" ")))?;
        let mut stdout = child.stdout.take().context("git stdout")?;
        let stdout = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stdout.read_to_string(&mut text);
            text
        });

        let mut stderr_text = String::new();
        if let Some(stderr) = child.stderr.take() {
            let mut line = Vec::new();
            for byte in BufReader::new(stderr).bytes() {
                let Ok(byte) = byte else { break };
                if byte != b'\n' && byte != b'\r' {
                    line.push(byte);
                    continue;
                }
                let text = String::from_utf8_lossy(&line);
                if let Some(update) = GitProgress::parse(&text) {
                    progress(update);
                }
                stderr_text.push_str(&text);
                stderr_text.push('\n');
                line.clear();
            }
            stderr_text.push_str(&String::from_utf8_lossy(&line));
        }

        let status = child.wait().context("waiting for git")?;
        let stdout = stdout.join().unwrap_or_default();
        if status.success() {
            return Ok(stdout);
        }
        let message = if stderr_text.trim().is_empty() {
            stdout.trim().to_string()
        } else {
            strip_ansi(stderr_text.trim())
        };
        bail!(
            "git {} failed: {message}",
            args.first().copied().unwrap_or_default()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::GitProgress;

    #[test]
    fn parses_git_and_hook_lines() {
        let p = GitProgress::parse("Writing objects:  45% (5/11), 2.1 KiB | 2.1 MiB/s").unwrap();
        assert_eq!(p.percent, Some(45.));
        assert_eq!(p.line, "Writing objects:  45% (5/11), 2.1 KiB | 2.1 MiB/s");

        let hook = GitProgress::parse("\u{1b}[38;2;56;56;56m┃\u{1b}[m  clippy ❯ ").unwrap();
        assert_eq!(hook.line, "clippy ❯");
        assert_eq!(hook.percent, None);

        assert_eq!(
            GitProgress::parse("\u{1b}[38;2;56;56;56m  ────────\u{1b}[m"),
            None
        );
        assert_eq!(GitProgress::parse("   "), None);
        assert_eq!(
            GitProgress::parse("summary: (done in 6.87 seconds)")
                .unwrap()
                .percent,
            None
        );
    }
}
