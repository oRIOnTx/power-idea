//! Per-hunk revert in the local-changes diff: the » arrows beside each change block, the
//! revert itself (on disk, or in an editor with unsaved edits) and its undo.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::{
    Diff, DiffDecoration, DiffFile, DiffGutterMarker, DiffLinePosition, DiffLineRange, DiffSide,
};
use gpui_kit::component::input::EditorState;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _};
use gpui_kit::*;
use vcs::{ChangeBlock, ChangeKind, FileChange};

use super::Workspace;
use super::git::LOCAL_CHANGES_DIFF;
use crate::editor::{CenterTab, DiffTab, HunkRevert, RevertUndo};

/// Undo entries kept per diff tab.
const MAX_UNDO: usize = 50;

/// Only edits of an existing file have hunks worth reverting one by one; for new and
/// deleted files a hunk is the whole file, which Rollback already covers.
fn revertible(kind: ChangeKind) -> bool {
    matches!(kind, ChangeKind::Modified | ChangeKind::Renamed)
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

impl Workspace {
    /// Shows `change` in the shared local-changes diff tab, diffing an open editor's unsaved
    /// text when it has some. `refresh` updates the tab in place without activating it.
    pub(super) fn load_local_diff(
        &mut self,
        change: FileChange,
        refresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.git.as_ref().map(|g| g.repo.clone()) else {
            return;
        };
        let abs_path = repo.root().join(&change.path);
        let unsaved = self
            .dirty_editor(&abs_path, cx)
            .map(|state| state.read(cx).value().to_string());
        cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let patch = match &unsaved {
                        Some(text) => repo.diff_file_with_text(&change, text)?,
                        None => repo.diff_file(&change)?,
                    };
                    let files = DiffFile::parse(&patch).map_err(|err| anyhow::anyhow!("{err:?}"))?;
                    let blocks = if revertible(change.kind) {
                        vcs::change_blocks(&patch)
                    } else {
                        Vec::new()
                    };
                    anyhow::Ok((change, files, blocks))
                })
                .await;
            this.update_in(cx, |ws, window, cx| match loaded {
                Ok((change, files, blocks)) => {
                    ws.show_local_diff(change, abs_path, files, blocks, refresh, window, cx);
                }
                Err(err) => window.push_notification(Notification::error(format!("{err:#}")), cx),
            })
            .ok();
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    fn show_local_diff(
        &mut self,
        change: FileChange,
        abs_path: PathBuf,
        files: Vec<DiffFile>,
        blocks: Vec<ChangeBlock>,
        refresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let existing = self.local_diff_ix();
        if files.is_empty() && !(refresh && existing.is_some()) {
            window.push_notification(Notification::info("No changes"), cx);
            return;
        }
        // All local-change diffs share one tab, like the JetBrains diff viewer.
        let title = format!("Δ {}", change.path.rsplit('/').next().unwrap_or(&change.path));
        let diff_path = files.first().map(|f| f.path().clone());
        match existing {
            Some(ix) if refresh => {
                if let Some(CenterTab::Diff(tab)) = self.tabs.get_mut(ix) {
                    tab.title = title;
                    tab.change_path = Some(change.path.clone());
                    tab.state.update(cx, |state, cx| state.set_files(files, cx));
                }
            }
            _ => {
                let key = LOCAL_CHANGES_DIFF.to_string();
                self.show_diff_tab(key, title, Some(change.path.clone()), files, window, cx);
            }
        }
        let Some(CenterTab::Diff(tab)) = self.local_diff_ix().and_then(|ix| self.tabs.get_mut(ix)) else {
            return;
        };
        tab.revert = diff_path
            .filter(|_| !blocks.is_empty())
            .map(|diff_path| HunkRevert {
                change,
                abs_path,
                diff_path,
                blocks,
                hovered: None,
            });
        cx.notify();
    }

    fn local_diff_ix(&self) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| matches!(t, CenterTab::Diff(d) if d.key == LOCAL_CHANGES_DIFF))
    }

    /// The local-changes diff tab, when it is the active one.
    fn active_local_diff(&mut self) -> Option<&mut DiffTab> {
        let ix = self.active_tab?;
        match self.tabs.get_mut(ix)? {
            CenterTab::Diff(tab) if tab.key == LOCAL_CHANGES_DIFF => Some(tab),
            _ => None,
        }
    }

    /// The editor of `path`, if it is open with unsaved edits.
    fn dirty_editor(&self, path: &Path, cx: &App) -> Option<Entity<EditorState>> {
        self.tabs.iter().find_map(|tab| match tab {
            CenterTab::Editor(tab) if same_file(&tab.path, path) && tab.is_dirty(cx) => {
                Some(tab.state.clone())
            }
            _ => None,
        })
    }

    /// Adds the » arrows (and the hovered block's highlight) to the local-changes diff.
    pub(super) fn with_hunk_arrows(&self, tab: &DiffTab, diff: Diff, cx: &mut Context<Self>) -> Diff {
        let Some(revert) = &tab.revert else { return diff };
        let path = revert.diff_path.clone();
        let mut index = HashMap::new();
        let markers: Vec<_> = revert
            .blocks
            .iter()
            .enumerate()
            .map(|(ix, block)| {
                let (modified, line) = block.anchor();
                let side = if modified {
                    DiffSide::Modified
                } else {
                    DiffSide::Original
                };
                let position = DiffLinePosition::new(path.clone(), side, line);
                index.insert(position.clone(), ix);
                DiffGutterMarker::new(SharedString::from(format!("revert-hunk-{ix}")), position)
                    .with_label("Revert hunk")
            })
            .collect();
        let highlight = cx.theme().primary.opacity(0.15);
        let decorations = revert
            .hovered
            .and_then(|ix| revert.blocks.get(ix))
            .map_or_else(Vec::new, |block| block_decorations(&path, block, highlight));
        let index = Rc::new(index);
        let weak = cx.entity().downgrade();
        diff.gutter_markers(markers)
            .decorations(decorations)
            .render_gutter_marker(move |marker, _, _| {
                let ix = index.get(marker.position()).copied().unwrap_or_default();
                let (hover, click) = (weak.clone(), weak.clone());
                div()
                    .id(SharedString::from(format!("revert-hunk-hover-{ix}")))
                    .on_hover(move |hovered, _, cx| {
                        hover.update(cx, |ws, cx| ws.hover_hunk(ix, *hovered, cx)).ok();
                    })
                    .child(
                        Button::new(SharedString::from(format!("revert-hunk-{ix}")))
                            .ghost()
                            .xsmall()
                            .label("»")
                            .tooltip("Revert hunk")
                            .on_click(move |_, window, cx| {
                                click.update(cx, |ws, cx| ws.revert_hunk(ix, window, cx)).ok();
                            }),
                    )
            })
    }

    fn hover_hunk(&mut self, ix: usize, hovered: bool, cx: &mut Context<Self>) {
        let Some(revert) = self.active_local_diff().and_then(|tab| tab.revert.as_mut()) else {
            return;
        };
        if hovered {
            revert.hovered = Some(ix);
        } else if revert.hovered == Some(ix) {
            revert.hovered = None;
        }
        cx.notify();
    }

    /// ⌥⌘Z in the diff: reverts the block under the selection (or the first block).
    pub(super) fn revert_selected_hunk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_local_diff() else {
            return;
        };
        let Some(revert) = &tab.revert else { return };
        let selected = tab.state.read(cx).selected_lines();
        let ix = selected
            .and_then(|range| {
                revert
                    .blocks
                    .iter()
                    .position(|block| block_contains(block, range.side(), range.start()))
            })
            .unwrap_or(0);
        self.revert_hunk(ix, window, cx);
    }

    fn revert_hunk(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((change, abs_path, block)) = self.active_local_diff().and_then(|tab| {
            let revert = tab.revert.as_ref()?;
            let block = revert.blocks.get(ix)?.clone();
            Some((revert.change.clone(), revert.abs_path.clone(), block))
        }) else {
            return;
        };
        if let Some(state) = self.dirty_editor(&abs_path, cx) {
            let before = state.read(cx).value().to_string();
            let Some(after) = vcs::revert_block(&before, &block) else {
                return self.hunk_moved(change, window, cx);
            };
            set_editor_text(&state, &after, window, cx);
            self.push_undo(RevertUndo {
                change: change.clone(),
                abs_path,
                in_buffer: true,
                before,
                after,
            });
            return self.load_local_diff(change, true, window, cx);
        }
        let path = abs_path.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let before = std::fs::read_to_string(&path)?;
                    let Some(after) = vcs::revert_block(&before, &block) else {
                        return anyhow::Ok(None);
                    };
                    std::fs::write(&path, &after)?;
                    Ok(Some((before, after)))
                })
                .await;
            this.update_in(cx, |ws, window, cx| match result {
                Ok(Some((before, after))) => {
                    let undo = RevertUndo {
                        change: change.clone(),
                        abs_path,
                        in_buffer: false,
                        before,
                        after,
                    };
                    ws.push_undo(undo);
                    ws.after_disk_change(change, window, cx);
                }
                Ok(None) => ws.hunk_moved(change, window, cx),
                Err(err) => {
                    let message = format!("Cannot revert the hunk: {err:#}");
                    window.push_notification(Notification::error(message), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn hunk_moved(&mut self, change: FileChange, window: &mut Window, cx: &mut Context<Self>) {
        let message = "The file changed since the diff was shown; the diff is refreshed.";
        window.push_notification(Notification::warning(message), cx);
        self.load_local_diff(change, true, window, cx);
    }

    fn push_undo(&mut self, undo: RevertUndo) {
        let Some(tab) = self.active_local_diff() else {
            return;
        };
        tab.undo.push(undo);
        if tab.undo.len() > MAX_UNDO {
            tab.undo.remove(0);
        }
    }

    fn after_disk_change(&mut self, change: FileChange, window: &mut Window, cx: &mut Context<Self>) {
        self.reload_clean_editors(window, cx);
        self.refresh_git(cx);
        self.load_local_diff(change, true, window, cx);
    }

    /// ⌘Z in the diff: puts back the text from before the last hunk revert, unless the file
    /// was changed again since.
    pub(super) fn undo_hunk_revert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(undo) = self.active_local_diff().and_then(|tab| tab.undo.pop()) else {
            return;
        };
        let changed =
            || Notification::warning("The file changed since the hunk was reverted; nothing undone.");
        if undo.in_buffer {
            let state = self.tabs.iter().find_map(|tab| match tab {
                CenterTab::Editor(tab) if same_file(&tab.path, &undo.abs_path) => Some(tab.state.clone()),
                _ => None,
            });
            match state {
                Some(state) if state.read(cx).value().as_ref() == undo.after => {
                    set_editor_text(&state, &undo.before, window, cx);
                    self.load_local_diff(undo.change, true, window, cx);
                }
                _ => window.push_notification(changed(), cx),
            }
            return;
        }
        let RevertUndo {
            change,
            abs_path,
            before,
            after,
            ..
        } = undo;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if std::fs::read_to_string(&abs_path)? != after {
                        return anyhow::Ok(false);
                    }
                    std::fs::write(&abs_path, before)?;
                    Ok(true)
                })
                .await;
            this.update_in(cx, |ws, window, cx| match result {
                Ok(true) => ws.after_disk_change(change, window, cx),
                Ok(false) => window.push_notification(changed(), cx),
                Err(err) => {
                    let message = format!("Cannot undo the hunk revert: {err:#}");
                    window.push_notification(Notification::error(message), cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

/// Replaces an editor's text as one undoable edit, keeping the caret and scroll position.
fn set_editor_text(state: &Entity<EditorState>, text: &str, window: &mut Window, cx: &mut App) {
    let text = text.to_string();
    state.update(cx, |state, cx| {
        let cursor = state.cursor_position();
        let scroll = state.scroll_offset();
        state.replace_all(text, window, cx);
        state.set_cursor_position(cursor, window, cx);
        state.set_scroll_offset(scroll, cx);
    });
}

fn block_contains(block: &ChangeBlock, side: DiffSide, line: usize) -> bool {
    let (start, len) = match side {
        DiffSide::Original => (block.old_index, block.old_lines.len()),
        DiffSide::Modified => (block.new_index, block.new_lines.len()),
    };
    (start + 1..=start + len).contains(&line)
}

/// Highlights a block's lines on both sides.
fn block_decorations(path: &SharedString, block: &ChangeBlock, color: Hsla) -> Vec<DiffDecoration> {
    let side = |side, start: usize, len: usize| {
        (len > 0).then(|| {
            let range = DiffLineRange::new(path.clone(), side, start + 1, start + len);
            DiffDecoration::new(range).with_background(color)
        })
    };
    [
        side(DiffSide::Original, block.old_index, block.old_lines.len()),
        side(DiffSide::Modified, block.new_index, block.new_lines.len()),
    ]
    .into_iter()
    .flatten()
    .collect()
}
