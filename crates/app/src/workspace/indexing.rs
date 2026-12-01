//! Keeps the project file index current without stalling on big projects: a full
//! walk on open and when ignore rules change, incremental updates for files
//! created or removed on disk, never more than one job at a time.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gpui_kit::*;
use search::{FileIndex, IgnoreFilter};

use super::Workspace;

/// How often the status bar redraws the file count of a running walk.
const PROGRESS_TICK: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum IndexJob {
    Full,
    /// Created, removed or renamed paths (absolute).
    Paths(BTreeSet<PathBuf>),
}

impl IndexJob {
    /// Folds a job that arrived while another one was running into the queued one.
    fn merge(self, next: Self) -> Self {
        match (self, next) {
            (Self::Paths(mut a), Self::Paths(b)) => {
                a.extend(b);
                Self::Paths(a)
            }
            _ => Self::Full,
        }
    }
}

/// Progress of a full walk, for the status bar.
#[derive(Debug, Clone)]
pub(super) struct IndexProgress {
    pub found: Arc<AtomicUsize>,
    /// Files in the previous index: the likely total, `0` on first open.
    pub expected: usize,
}

impl IndexProgress {
    /// Percent done when the total can be estimated; never 100 while still walking.
    pub fn percent(&self) -> Option<f32> {
        if self.expected == 0 {
            return None;
        }
        let found = self.found.load(Ordering::Relaxed);
        #[expect(
            clippy::cast_precision_loss,
            reason = "file counts are far below f32 precision limits"
        )]
        Some((found as f32 / self.expected as f32 * 100.).min(99.))
    }
}

#[derive(Debug, Default)]
pub(super) struct Indexer {
    running: bool,
    queued: Option<IndexJob>,
    pub progress: Option<IndexProgress>,
}

impl Workspace {
    /// Rebuilds the file index in the background.
    pub(crate) fn reindex(&mut self, cx: &mut Context<Self>) {
        self.queue_index(IndexJob::Full, cx);
    }

    pub(super) fn queue_index(&mut self, job: IndexJob, cx: &mut Context<Self>) {
        if self.indexer.running {
            let queued = self.indexer.queued.take();
            self.indexer.queued = Some(queued.map_or(job.clone(), |q| q.merge(job)));
            return;
        }
        self.indexer.running = true;
        let root = self.root.clone();
        let exclude = self.project.exclude.clone();
        let (index, filter) = (self.index.clone(), self.ignore_filter.clone());
        let found = Arc::new(AtomicUsize::new(0));
        if job == IndexJob::Full {
            self.indexer.progress = Some(IndexProgress {
                found: found.clone(),
                expected: index.len(),
            });
            self.tick_index_progress(cx);
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    match job {
                        IndexJob::Full => {
                            let index = FileIndex::build_with_progress(&root, &exclude, &found);
                            let filter = IgnoreFilter::new(&root, &exclude, &index.gitignores());
                            (Some(index), Some(filter))
                        }
                        IndexJob::Paths(paths) => {
                            let mut index = (*index).clone();
                            let changed = index.apply_changes(paths.iter().map(PathBuf::as_path), &filter);
                            (changed.then_some(index), None)
                        }
                    }
                })
                .await;
            this.update(cx, |ws, cx| {
                let (index, filter) = result;
                if let Some(index) = index {
                    ws.index = Arc::new(index);
                }
                if let Some(filter) = filter {
                    ws.ignore_filter = Arc::new(filter);
                }
                ws.indexer.running = false;
                ws.indexer.progress = None;
                if let Some(next) = ws.indexer.queued.take() {
                    ws.queue_index(next, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Redraws while a full walk runs, so the status bar shows its file count.
    fn tick_index_progress(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PROGRESS_TICK).await;
                let running = this.update(cx, |ws, cx| {
                    cx.notify();
                    ws.indexer.progress.is_some()
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use super::{IndexJob, IndexProgress};

    #[test]
    fn merges_queued_jobs() {
        let paths = |p: &[&str]| IndexJob::Paths(p.iter().map(PathBuf::from).collect());
        assert_eq!(paths(&["/a"]).merge(paths(&["/b"])), paths(&["/a", "/b"]));
        assert_eq!(paths(&["/a"]).merge(IndexJob::Full), IndexJob::Full);
        assert_eq!(IndexJob::Full.merge(paths(&["/a"])), IndexJob::Full);
    }

    #[test]
    fn estimates_progress_from_previous_index() {
        let progress = |found, expected| IndexProgress {
            found: Arc::new(AtomicUsize::new(found)),
            expected,
        };
        assert_eq!(progress(10, 0).percent(), None);
        assert_eq!(progress(50, 200).percent(), Some(25.));
        assert_eq!(progress(300, 200).percent(), Some(99.));
    }
}
