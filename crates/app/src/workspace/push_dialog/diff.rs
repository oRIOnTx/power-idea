//! A file's change in the Push dialog, shown side by side in a dialog stacked on top of it,
//! so the push is still there to confirm after looking.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use vcs::CommitFile;

use super::PushDialog;

const DIFF_WIDTH: f32 = 1100.;
const DIFF_HEIGHT: f32 = 620.;

/// Which change of the file to show.
enum Source {
    /// The file in one outgoing commit.
    Commit(String),
    /// The file over all outgoing commits together (a `git diff` range).
    Range(String),
}

impl PushDialog {
    /// Shows what the selection (one commit, or the whole branch) does to `file`.
    pub(super) fn show_file_diff(&self, file: CommitFile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(outgoing) = self.outgoing() else { return };
        let source = match self.selected {
            Some(ix) => outgoing.commits.get(ix).map(|c| Source::Commit(c.hash.clone())),
            None => outgoing.range.clone().map(Source::Range),
        };
        let Some(source) = source else { return };
        let title = match &source {
            Source::Commit(hash) => format!("{} · {}", file.path, hash.get(..8).unwrap_or(hash)),
            Source::Range(_) => format!("{} · {}", file.path, outgoing.local),
        };
        let repo = self.repo.clone();
        cx.spawn_in(window, async move |_, cx| {
            let files = cx
                .background_spawn(async move {
                    let patch = match source {
                        Source::Commit(hash) => repo.commit_file_diff(&hash, &file.path),
                        Source::Range(range) => repo.range_file_diff(&range, &file),
                    }?;
                    DiffFile::parse(&patch).map_err(|err| anyhow::anyhow!("{err:?}"))
                })
                .await;
            cx.update(|window, cx| match files {
                Ok(files) if files.is_empty() => {
                    window.push_notification(Notification::info("No changes"), cx);
                }
                Ok(files) => open_diff_dialog(title, files, window, cx),
                Err(err) => window.push_notification(Notification::error(format!("{err:#}")), cx),
            })
            .ok();
        })
        .detach();
    }
}

fn open_diff_dialog(title: String, files: Vec<DiffFile>, window: &mut Window, cx: &mut App) {
    let state = cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Split));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.w(px(DIFF_WIDTH)).title(title.clone()).child(
            div().h(px(DIFF_HEIGHT)).overflow_hidden().child(
                Diff::new(&state)
                    .line_number(true)
                    .syntax_highlight(true)
                    .size_full(),
            ),
        )
    });
}
