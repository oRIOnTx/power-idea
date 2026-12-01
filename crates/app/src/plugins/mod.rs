//! Settings → Recommended Plugins: the curated catalog of Claude Code plugins, what is installed
//! (`claude plugin list --json`, read in the background) and the page's search and filters.

mod card;
mod dialogs;
mod page;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use claude_integration::plugins::{Catalog, Entry, Query, Snapshot, Status, stack, status};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::*;

use crate::claude::{self, Binary};

pub use page::page;

pub struct PluginsState {
    pub catalog: Result<Catalog, String>,
    /// The last detection; `None` until the first one finishes.
    pub snapshot: Option<Snapshot>,
    pub detecting: bool,
    /// Why the last detection failed (the previous snapshot stays shown).
    pub error: Option<String>,
    pub query: Query,
    /// Plugin ids with a `claude plugin` command running in a terminal tab.
    pub busy: HashSet<String>,
    search: Option<(Entity<InputState>, Subscription)>,
    stacks: HashMap<PathBuf, Vec<&'static str>>,
}

impl Global for PluginsState {}

pub fn init(cx: &mut App) {
    let catalog = Catalog::bundled().map_err(|err| {
        error_journal::report(&err, "loading the recommended plugins catalog");
        format!("{err:#}")
    });
    cx.set_global(PluginsState {
        catalog,
        snapshot: None,
        detecting: false,
        error: None,
        query: Query::default(),
        busy: HashSet::new(),
        search: None,
        stacks: HashMap::new(),
    });
}

fn state(cx: &App) -> &PluginsState {
    cx.global::<PluginsState>()
}

/// Status of `entry` in `project`; `None` while nothing has been detected yet.
pub fn status_of(entry: &Entry, project: &Path, cx: &App) -> Option<Status> {
    state(cx)
        .snapshot
        .as_ref()
        .map(|s| s.status(entry, Some(project)))
}

/// Re-reads the installed plugins in the background. Needs `claude`; while it is still being
/// detected this is retried by the page.
pub fn refresh(cx: &mut App) {
    let binary = claude::state(cx).binary.clone();
    let claude = match binary {
        Binary::Found { path, .. } => path,
        Binary::Detecting => return,
        Binary::Missing(reason) => {
            let state = cx.global_mut::<PluginsState>();
            state.error = Some(format!("{reason}: installed plugins cannot be detected."));
            return;
        }
    };
    let state = cx.global_mut::<PluginsState>();
    if state.detecting {
        return;
    }
    state.detecting = true;
    let marketplaces: Vec<String> = state.catalog.as_ref().map_or_default(|c| {
        let mut names: Vec<String> = c.installable().map(|e| e.marketplace.clone()).collect();
        names.sort();
        names.dedup();
        names
    });
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move { detect(&claude, &marketplaces) })
            .await;
        cx.update(|cx| {
            let state = cx.global_mut::<PluginsState>();
            state.detecting = false;
            match result {
                Ok(snapshot) => {
                    state.snapshot = Some(snapshot);
                    state.error = None;
                }
                Err(err) => {
                    error_journal::report(&err, "detecting installed Claude Code plugins");
                    state.error = Some(format!("{err:#}"));
                }
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

fn detect(claude: &Path, marketplaces: &[String]) -> Result<Snapshot> {
    use anyhow::Context as _;
    let out = std::process::Command::new(claude)
        .args(["plugin", "list", "--json"])
        .output()
        .with_context(|| format!("running {} plugin list", claude.display()))?;
    if !out.status.success() {
        anyhow::bail!(
            "claude plugin list failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let installed = status::parse_installed(&String::from_utf8_lossy(&out.stdout))?;
    let home = claude::claude_home().unwrap_or_default();
    // A marketplace that was never added has no local copy: its updates are just unknown.
    let latest = marketplaces
        .iter()
        .filter_map(|name| {
            let text = std::fs::read_to_string(status::marketplace_file(&home, name)).ok()?;
            Some((name.clone(), status::marketplace_versions(&text).ok()?))
        })
        .collect();
    Ok(Snapshot { installed, latest })
}

/// Marks plugins as having a command running (their buttons show a spinner).
pub fn start_batch(ids: &[String], cx: &mut App) {
    cx.global_mut::<PluginsState>().busy.extend(ids.iter().cloned());
    cx.refresh_windows();
}

/// The terminal command ended: clear the marks and detect again.
pub fn finish_batch(ids: &[String], cx: &mut App) {
    let state = cx.global_mut::<PluginsState>();
    for id in ids {
        state.busy.remove(id);
    }
    refresh(cx);
}

/// The project's stacks; detected in the background on first use.
fn stacks(root: &Path, cx: &mut App) -> Vec<&'static str> {
    if let Some(stacks) = state(cx).stacks.get(root) {
        return stacks.clone();
    }
    cx.global_mut::<PluginsState>()
        .stacks
        .insert(root.to_path_buf(), Vec::new());
    let root = root.to_path_buf();
    cx.spawn(async move |cx| {
        let dir = root.clone();
        let found = cx.background_spawn(async move { stack::detect_dir(&dir) }).await;
        cx.update(|cx| {
            cx.global_mut::<PluginsState>().stacks.insert(root, found);
            cx.refresh_windows();
        });
    })
    .detach();
    Vec::new()
}

/// The search box, created on first render; typing re-filters the page.
fn search_input(window: &mut Window, cx: &mut App) -> Entity<InputState> {
    if let Some((input, _)) = &state(cx).search {
        return input.clone();
    }
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search plugins"));
    let subscription = cx.subscribe(&input, |input, event: &InputEvent, cx| {
        if matches!(event, InputEvent::Change) {
            let text = input.read(cx).value().to_string();
            cx.global_mut::<PluginsState>().query.text = text;
            cx.refresh_windows();
        }
    });
    cx.global_mut::<PluginsState>().search = Some((input.clone(), subscription));
    input
}

/// Changes the query and redraws.
fn update_query(cx: &mut App, update: impl FnOnce(&mut Query)) {
    update(&mut cx.global_mut::<PluginsState>().query);
    cx.refresh_windows();
}
