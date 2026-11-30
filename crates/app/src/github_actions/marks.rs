//! Checkboxes on jobs and steps: the marked steps' logs are copied together, job by job, with a
//! heading per step; logs not loaded in the tab yet are fetched first.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ci::{Job, ParsedLog};
use gpui_kit::*;

use super::rows::{self, LogState};
use super::{CiEvent, CiView};

/// How much of a job is marked: drives its checkbox (checked / indeterminate / empty).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobMark {
    All,
    Some,
    None,
}

pub fn job_mark(job: &Job, marked: &HashSet<(u64, u32)>) -> JobMark {
    let count = job
        .steps
        .iter()
        .filter(|s| marked.contains(&(job.id, s.number)))
        .count();
    match count {
        0 => JobMark::None,
        n if n == job.steps.len() => JobMark::All,
        _ => JobMark::Some,
    }
}

/// The marked steps' logs in run order, each under a `## job › step` heading.
pub fn marked_text(
    jobs: &[Job],
    logs: &HashMap<u64, Arc<ParsedLog>>,
    marked: &HashSet<(u64, u32)>,
) -> String {
    let mut sections = Vec::new();
    for job in jobs {
        for step in job.steps.iter().filter(|s| marked.contains(&(job.id, s.number))) {
            let body = match logs.get(&job.id) {
                _ if job.state().is_active() => "(still running: the log comes when the job finishes)".into(),
                None => "(the log is not available)".into(),
                Some(log) => rows::step_lines(log, step.number)
                    .and_then(|range| log.lines.get(range))
                    .filter(|lines| !lines.is_empty())
                    .map_or_else(
                        || "(no output)".into(),
                        |lines| {
                            lines
                                .iter()
                                .map(|l| l.text.as_str())
                                .collect::<Vec<_>>()
                                .join("\n")
                        },
                    ),
            };
            sections.push(format!("## {} › {}\n{body}", job.name, step.name));
        }
    }
    sections.join("\n\n")
}

impl CiView {
    pub(crate) fn marked_count(&self) -> usize {
        self.detail.as_ref().map_or(0, |d| d.marked.len())
    }

    pub(crate) fn toggle_step_mark(&mut self, job: usize, step: usize, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_mut() else {
            return;
        };
        let Some(key) = detail
            .jobs
            .get(job)
            .and_then(|j| Some((j.id, j.steps.get(step)?.number)))
        else {
            return;
        };
        if !detail.marked.remove(&key) {
            detail.marked.insert(key);
        }
        cx.notify();
    }

    /// A fully marked job is cleared; otherwise every step of it gets marked.
    pub(crate) fn toggle_job_mark(&mut self, job: usize, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_mut() else {
            return;
        };
        let Some(j) = detail.jobs.get(job) else {
            return;
        };
        let keys = j.steps.iter().map(|s| (j.id, s.number));
        if job_mark(j, &detail.marked) == JobMark::All {
            for key in keys {
                detail.marked.remove(&key);
            }
        } else {
            detail.marked.extend(keys);
        }
        cx.notify();
    }

    pub(crate) fn clear_marks(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = self.detail.as_mut() {
            detail.marked.clear();
        }
        cx.notify();
    }

    /// Copies the marked steps' logs; finished jobs whose log is not loaded are fetched first.
    pub(crate) fn copy_marked(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.as_ref().filter(|d| !d.marked.is_empty()) else {
            return;
        };
        let jobs = detail.jobs.clone();
        let marked = detail.marked.clone();
        let mut logs: HashMap<u64, Arc<ParsedLog>> = detail
            .logs
            .iter()
            .filter_map(|(id, state)| match state {
                LogState::Ready(log) => Some((*id, log.clone())),
                _ => None,
            })
            .collect();
        let missing: Vec<Job> = jobs
            .iter()
            .filter(|j| !j.state().is_active() && !logs.contains_key(&j.id))
            .filter(|j| j.steps.iter().any(|s| marked.contains(&(j.id, s.number))))
            .cloned()
            .collect();
        let client = self.client.clone();
        let run_id = detail.run_id;
        let steps = marked.len();
        cx.spawn(async move |this, cx| {
            let (text, fetched) = cx
                .background_spawn(async move {
                    let mut fetched = Vec::new();
                    for job in missing {
                        let Some(raw) = client.as_ref().and_then(|c| c.job_log(job.id).ok()) else {
                            continue;
                        };
                        let log = Arc::new(ci::parse_log(&raw, &job.steps));
                        logs.insert(job.id, log.clone());
                        fetched.push((job.id, log));
                    }
                    (marked_text(&jobs, &logs, &marked), fetched)
                })
                .await;
            this.update(cx, |view, cx| {
                if let Some(detail) = view.detail.as_mut().filter(|d| d.run_id == run_id) {
                    for (job_id, log) in fetched {
                        detail.logs.insert(job_id, LogState::Ready(log));
                    }
                }
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                cx.emit(CiEvent::Notify {
                    title: "Logs copied".into(),
                    body: format!("{steps} step{}", if steps == 1 { "" } else { "s" }),
                    failed: false,
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::Arc;

    use ci::{Job, Step};

    use super::{JobMark, job_mark, marked_text};

    fn step(number: u32) -> Step {
        Step {
            name: format!("step {number}"),
            status: "completed".into(),
            conclusion: Some("success".into()),
            number,
            started_at: Some(format!("2026-11-25T10:00:0{}Z", number - 1)),
            completed_at: Some(format!("2026-11-25T10:00:0{number}Z")),
        }
    }

    fn job(id: u64, status: &str, steps: u32) -> Job {
        Job {
            id,
            name: format!("job {id}"),
            status: status.into(),
            conclusion: (status == "completed").then(|| "success".into()),
            started_at: None,
            completed_at: None,
            html_url: None,
            steps: (1..=steps).map(step).collect(),
        }
    }

    const LOG: &str = "2026-11-25T10:00:00.1000000Z ##[group]Run one\n\
                       2026-11-25T10:00:00.2000000Z first\n\
                       2026-11-25T10:00:00.3000000Z ##[endgroup]\n\
                       2026-11-25T10:00:01.1000000Z ##[group]Run two\n\
                       2026-11-25T10:00:01.2000000Z second\n";

    #[test]
    fn job_checkbox_follows_its_steps() {
        let job = job(1, "completed", 2);
        let mut marked = HashSet::new();
        assert_eq!(job_mark(&job, &marked), JobMark::None);
        marked.insert((1, 2));
        assert_eq!(job_mark(&job, &marked), JobMark::Some);
        marked.insert((1, 1));
        assert_eq!(job_mark(&job, &marked), JobMark::All);
    }

    #[test]
    fn copies_marked_steps_in_run_order() {
        let jobs = vec![
            job(1, "completed", 2),
            job(2, "completed", 1),
            job(3, "in_progress", 1),
        ];
        let log = Arc::new(ci::parse_log(LOG, &jobs[0].steps));
        let logs = HashMap::from([(1, log)]);
        let marked = HashSet::from([(3, 1), (1, 2), (2, 1)]);
        let text = marked_text(&jobs, &logs, &marked);
        let headings: Vec<&str> = text.lines().filter(|l| l.starts_with("## ")).collect();
        assert_eq!(
            headings,
            ["## job 1 › step 2", "## job 2 › step 1", "## job 3 › step 1"]
        );
        assert!(text.contains("second") && !text.contains("first"), "{text}");
        assert!(text.contains("(the log is not available)"));
        assert!(text.contains("(still running"));
    }
}
