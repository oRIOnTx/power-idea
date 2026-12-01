//! Shows what a running git operation is doing: label, elapsed time and the
//! last line git or a hook printed (`✔️ clippy`, `Writing objects: 45%`), so a
//! push stuck in a slow pre-push hook does not look frozen.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::*;
use vcs::GitProgress;

use super::Workspace;

/// Redraw rate of the elapsed time and progress line.
const TICK: Duration = Duration::from_millis(250);
/// Longest progress line shown in the status bar.
const MAX_LINE_CHARS: usize = 60;

/// Where a background git command reports its progress lines.
pub(super) fn progress_sink(slot: &Arc<Mutex<GitProgress>>) -> impl Fn(GitProgress) + Send + 'static {
    let slot = slot.clone();
    move |update| *slot.lock().unwrap_or_else(PoisonError::into_inner) = update
}

/// "Push… 7s · clippy ❯", the line shortened to fit the status bar.
fn busy_label(label: &str, elapsed: Duration, line: &str) -> String {
    let mut text = format!("{label}… {}s", elapsed.as_secs());
    if !line.is_empty() {
        text.push_str(" · ");
        if line.chars().count() > MAX_LINE_CHARS {
            text.extend(line.chars().take(MAX_LINE_CHARS - 1));
            text.push('…');
        } else {
            text.push_str(line);
        }
    }
    text
}

impl Workspace {
    /// Redraws while a git operation runs, so its elapsed time and output stay current.
    pub(super) fn tick_git_busy(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let busy = this.update(cx, |ws, cx| {
                    cx.notify();
                    ws.git.as_ref().is_some_and(|g| g.busy.is_some())
                });
                if !matches!(busy, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Status bar chip for the running git operation.
    pub(super) fn render_git_busy(&self, cx: &App) -> Option<AnyElement> {
        let git = self.git.as_ref()?;
        let (label, since) = (git.busy?, git.busy_since?);
        let progress = git
            .progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let chip = h_flex()
            .gap_1p5()
            .whitespace_nowrap()
            .text_color(cx.theme().primary)
            .child(Icon::new(IconName::LoaderCircle).xsmall())
            .child(busy_label(label, since.elapsed(), &progress.line));
        let chip = match progress.percent {
            Some(percent) => chip.child(
                div()
                    .w(px(80.))
                    .child(Progress::new("git-progress").value(percent)),
            ),
            None => chip,
        };
        Some(chip.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::busy_label;

    #[test]
    fn labels_running_operation() {
        assert_eq!(busy_label("Push", Duration::from_millis(7400), ""), "Push… 7s");
        assert_eq!(
            busy_label("Push", Duration::from_secs(2), "clippy ❯"),
            "Push… 2s · clippy ❯"
        );
        let long = "x".repeat(100);
        let label = busy_label("Push", Duration::ZERO, &long);
        assert!(label.ends_with('…') && label.chars().count() == "Push… 0s · ".chars().count() + 60);
    }
}
