//! One project window: project tree, editor tabs, status bar and pickers.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::component::diff::Diff;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tree::{TreeEvent, TreeState};
use gpui_kit::component::{
    ActiveTheme as _, WindowExt as _, h_flex, h_resizable, resizable_panel, v_flex, v_resizable,
};
use gpui_kit::*;
use search::{FileIndex, IgnoreFilter};

use crate::actions::*;
use crate::config::{AppConfig, ProjectSettings};
use crate::editor::CenterTab;
use crate::palette::{Palette, PaletteMode, PaletteSource};
use crate::project_tree;
use crate::terminal::TerminalView;

mod action_handlers;
mod annotate;
mod annotate_view;
mod branches;
mod breadcrumbs;
mod busy_terminals;
mod change_select;
mod chrome;
mod ci_tab;
mod claude_audit;
pub use claude_audit::{AuditNotify, fix_label};
mod claude_terminal;
mod close_confirm;
mod code_nav;
mod conflicts;
mod conflicts_chunk;
mod conflicts_view;
mod database_panel;
mod database_tree;
mod debug;
mod docker_panel;
mod docker_view;
mod editors;
mod errors_tab;
mod extension_requests;
mod extensions;
mod file_clipboard;
mod files;
mod fs_watch;
mod git;
mod git_busy;
mod git_log;
mod git_panel;
mod hunk_revert;
mod ignore_hints;
mod indexing;
mod insights_advice;
mod insights_panel;
mod insights_parts;
mod insights_view;
mod mcp_ci_tools;
mod mcp_code_tools;
mod mcp_tools;
mod navigation;
mod pinned_tabs;
mod plugin_runs;
mod preview_view;
mod push_dialog;
mod remote;
mod replace_in_files;
mod right_sidebar;
mod run_configs;
mod save_on_close;
mod session_state;
mod sidebar;
mod terminal_panel;
mod tree_select;
mod typing;
mod unsaved;
mod usages_panel;
mod window_tabs;

pub(crate) use insights_panel::clear_insights;
pub(crate) use remote::mcp as remote_mcp;
pub(crate) use unsaved::{request_quit, store_recovery};

const MAX_RECENT_FILES: usize = 50;

/// All open project windows, used for routing MCP calls and focusing
/// an already open project.
#[derive(Default)]
pub struct Workspaces(Vec<(AnyWindowHandle, WeakEntity<Workspace>)>);

impl Global for Workspaces {}

impl Workspaces {
    fn register(window: AnyWindowHandle, workspace: WeakEntity<Workspace>, cx: &mut App) {
        let list = &mut cx.default_global::<Workspaces>().0;
        list.retain(|(_, ws)| ws.upgrade().is_some());
        list.push((window, workspace));
    }

    /// Open workspaces with their windows.
    pub fn live(cx: &App) -> Vec<(AnyWindowHandle, Entity<Workspace>)> {
        cx.try_global::<Workspaces>().map_or_default(|w| {
            w.0.iter()
                .filter_map(|(h, ws)| Some((*h, ws.upgrade()?)))
                .collect()
        })
    }
}

/// Marker type keying one "language server failed" notification per server.
struct ServerFailureNotice;
/// The one notification of the Claude Code security check.
struct ClaudeAuditNotice;

/// A notification change queued outside a window context, applied on render.
enum Notice {
    /// Replaces the failure notification of a language server.
    ServerFailed {
        server_id: String,
        notification: Box<Notification>,
    },
    /// Removes it once the server is running again.
    ServerRecovered {
        server_id: String,
    },
    Error(String),
    /// Any other notification (e.g. a GitHub Actions run finished).
    Plain(Box<Notification>),
    /// Replaces the Claude Code security notification; `None` removes it.
    ClaudeAudit(Option<Box<Notification>>),
}

impl Notice {
    fn show(self, window: &mut Window, cx: &mut App) {
        match self {
            Self::ServerFailed {
                server_id,
                notification,
            } => {
                window.remove_notification1::<ServerFailureNotice>(server_id.clone(), cx);
                window.push_notification((*notification).id1::<ServerFailureNotice>(server_id), cx);
            }
            Self::ServerRecovered { server_id } => {
                window.remove_notification1::<ServerFailureNotice>(server_id, cx);
            }
            Self::Error(message) => window.push_notification(Notification::error(message), cx),
            Self::Plain(notification) => window.push_notification(*notification, cx),
            Self::ClaudeAudit(notification) => {
                window.remove_notification::<ClaudeAuditNotice>(cx);
                if let Some(notification) = notification {
                    window.push_notification((*notification).id::<ClaudeAuditNotice>(), cx);
                }
            }
        }
    }
}

/// Tool window shown below the editor.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BottomPanel {
    Terminal,
    GitLog,
    Usages,
    Debug,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LeftPanel {
    Project,
    Commit,
    Insights,
}

pub struct Workspace {
    root: PathBuf,
    /// LightEdit: a quick window for files opened outside any project (Finder, CLI). No
    /// index, git, language servers or saved state; `root` is only the first file's folder.
    light: bool,
    focus_handle: FocusHandle,
    tree: Entity<TreeState>,
    /// The project view (root row + tree): keeps ⌘X / ⌘C / ⌘V in the tree's key context
    /// when focus is on the root row or comes back from a tree context menu.
    project_focus: FocusHandle,
    expanded: HashSet<String>,
    /// What the Project tree hides; rebuilt when the setting changes.
    tree_filter: project_tree::TreeFilter,
    /// Files waiting for Paste in the project tree.
    file_clipboard: Option<crate::file_ops::FileClipboard>,
    tree_selection: crate::tree_selection::TreeSelection,
    conflicts: conflicts::ConflictsState,
    /// The tree row the keyboard cursor was last put on by us; any other row
    /// selected in the tree (arrow keys) replaces the multi-selection.
    tree_cursor: Option<String>,
    index: Arc<FileIndex>,
    /// Git ignore rules and noise the file watcher skips; rebuilt with the index.
    ignore_filter: Arc<IgnoreFilter>,
    indexer: indexing::Indexer,
    tabs: Vec<CenterTab>,
    active_tab: Option<usize>,
    /// Most recently used first, relative to `root`.
    recent_files: Vec<String>,
    show_project_view: bool,
    /// The project root row is collapsed: the tree under it is hidden.
    root_collapsed: bool,
    /// The project root row is selected (Paste goes into the root); only while nothing
    /// in the tree is selected.
    root_selected: bool,
    left_panel: LeftPanel,
    git: Option<git::GitState>,
    git_log: Option<git_log::GitLogState>,
    /// Files annotated with git blame in this session; reopening one annotates it again.
    annotated: HashSet<PathBuf>,
    /// The open Branches popup under the title bar's branch widget.
    branches_popup: Option<(Entity<crate::branches_popup::BranchesPopup>, Subscription)>,
    /// Open editors, read by word completion.
    open_buffers: crate::word_completion::OpenBuffers,
    /// Run configurations (user + detected) and the one Run (⌃R) starts.
    run_configs: Vec<run::RunConfig>,
    selected_run: Option<String>,
    breakpoints: debug::Breakpoints,
    debug: Option<debug::DebugSession>,
    /// Docker panel state; created the first time the panel opens.
    docker: Option<docker_panel::DockerState>,
    /// Claude Session Insights; created the first time the panel opens.
    insights: Option<insights_panel::InsightsState>,
    /// The open right-sidebar tool window (Database, Docker, Remote Files), if any.
    right_panel: Option<right_sidebar::RightPanel>,
    /// Width of the right sidebar (dragged at its left edge).
    right_width: Pixels,
    /// Remote Files tool window; created when first opened.
    remote: Option<remote::RemoteState>,
    /// GitHub Actions tab; created the first time it opens, kept (and polling slowly for the
    /// HEAD badge) after its tab closes.
    ci: Option<ci_tab::CiHandle>,
    usages: Option<usages_panel::UsagesState>,
    project: ProjectSettings,
    /// Languages whose "install a language server" banner was dismissed.
    dismissed_language_hints: HashSet<String>,
    lsp: crate::language::LspStore,
    /// Extension processes of this project.
    extensions: extensions::ExtensionHosts,
    /// Latest diagnostics per file, as published by language servers.
    diagnostics: std::collections::HashMap<PathBuf, Vec<lsp::lsp_types::Diagnostic>>,
    nav: navigation::NavHistory,
    /// Suppresses history recording while navigating programmatically.
    nav_paused: bool,
    /// Workspace state as last written to `.power-idea/workspace.toml`.
    saved_session: Option<crate::session::Session>,
    databases: crate::database::DatabaseStore,
    /// Notifications raised outside of a window context, shown on next render.
    pending_notices: Vec<Notice>,
    /// Last result of the Claude Code security check (`claude_audit`).
    claude_findings: Vec<claude_integration::audit::Finding>,
    /// Which section the Settings tab opens on (`open_settings_at`).
    settings_target: crate::settings::SettingsTarget,
    /// Console to open once its data source finishes connecting.
    pending_console: Option<database_panel::PendingConsole>,
    /// Watches the project folder for changes made outside the IDE.
    watcher: Option<notify::RecommendedWatcher>,
    terminals: Vec<Entity<TerminalView>>,
    /// Result of the running-terminals check for the close in progress (`busy_terminals`).
    terminals_checked: Option<bool>,
    /// Modified files are being written before the window closes (`save_on_close`).
    saving_on_close: bool,
    active_terminal: usize,
    /// Pinned and renamed terminal tabs (`pinned_tabs`).
    pins: pinned_tabs::PinState,
    show_bottom: bool,
    bottom_panel: BottomPanel,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut workspace = Self::create(root, false, window, cx);
        workspace.reindex(cx);
        workspace.init_git(window, cx);
        workspace.start_watching(window, cx);
        workspace.load_run_configs(false, window, cx);
        workspace.start_lsp_event_loop(cx);
        workspace.preload_language_servers(cx);
        workspace.start_extensions(window, cx);
        workspace.check_claude_config(AuditNotify::Warnings, cx);
        let this = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            this.update(cx, |ws, cx| ws.restore_session(window, cx)).ok();
        });
        workspace
    }

    /// A LightEdit window showing `file`; skips everything a project needs, so it opens instantly.
    pub fn new_light(file: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let folder = file.parent().map_or_else(|| file.clone(), Path::to_path_buf);
        let mut workspace = Self::create(folder, true, window, cx);
        workspace.show_project_view = false;
        let this = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            this.update(cx, |ws, cx| ws.open_path(&file, None, window, cx))
                .ok();
        });
        workspace
    }

    pub fn is_light(&self) -> bool {
        self.light
    }

    fn create(root: PathBuf, light: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let expanded = HashSet::new();
        let tree_filter = Self::tree_filter(cx);
        let items = project_tree::build_items(&root, "", &expanded, tree_filter);
        let tree = cx.new(|cx| TreeState::new(cx).items(items));
        let tree_subscription = cx.subscribe(&tree, |this, _, event: &TreeEvent, cx| {
            match event {
                TreeEvent::Expanded(id) => this.expanded.insert(id.to_string()),
                TreeEvent::Collapsed(id) => this.expanded.remove(&id.to_string()),
            };
            this.refresh_tree(cx);
        });
        let tree_cursor_subscription = cx.observe(&tree, |this, tree, cx| this.follow_tree_cursor(&tree, cx));
        let config_subscription = cx.observe_global::<AppConfig>(|this, cx| {
            let filter = Self::tree_filter(cx);
            if filter != this.tree_filter {
                this.tree_filter = filter;
                this.refresh_tree(cx);
            }
        });

        let project = ProjectSettings::load(&root);
        let lsp = crate::language::LspStore::new(root.clone());
        let databases = crate::database::DatabaseStore::load(&root);
        let ignore_filter = Arc::new(IgnoreFilter::new(&root, &project.exclude, &[]));
        let workspace = Self {
            root,
            light,
            project,
            dismissed_language_hints: HashSet::new(),
            lsp,
            extensions: extensions::ExtensionHosts::default(),
            diagnostics: std::collections::HashMap::default(),
            databases,
            pending_console: None,
            pending_notices: Vec::new(),
            claude_findings: Vec::new(),
            settings_target: crate::settings::SettingsTarget::default(),
            nav: navigation::NavHistory::default(),
            nav_paused: false,
            saved_session: None,
            focus_handle: cx.focus_handle(),
            tree,
            project_focus: cx.focus_handle(),
            expanded,
            tree_filter,
            file_clipboard: None,
            tree_selection: crate::tree_selection::TreeSelection::default(),
            conflicts: conflicts::ConflictsState::default(),
            tree_cursor: None,
            index: Arc::default(),
            ignore_filter,
            indexer: indexing::Indexer::default(),
            tabs: Vec::new(),
            active_tab: None,
            recent_files: Vec::new(),
            show_project_view: true,
            root_collapsed: false,
            root_selected: false,
            left_panel: LeftPanel::Project,
            git: None,
            git_log: None,
            annotated: HashSet::new(),
            branches_popup: None,
            open_buffers: crate::word_completion::OpenBuffers::default(),
            run_configs: Vec::new(),
            selected_run: None,
            breakpoints: debug::Breakpoints::default(),
            debug: None,
            docker: None,
            insights: None,
            remote: None,
            right_panel: None,
            right_width: right_sidebar::DEFAULT_WIDTH,
            ci: None,
            usages: None,
            watcher: None,
            terminals: Vec::new(),
            terminals_checked: None,
            saving_on_close: false,
            active_terminal: 0,
            pins: pinned_tabs::PinState::default(),
            show_bottom: false,
            bottom_panel: BottomPanel::Terminal,
            _subscriptions: vec![tree_subscription, tree_cursor_subscription, config_subscription],
        };
        workspace.focus_handle.focus(window, cx);
        workspace.guard_window_close(window, cx);
        Workspaces::register(window.window_handle(), cx.entity().downgrade(), cx);
        workspace
    }

    pub fn root(&self) -> &PathBuf {
        &self.root
    }

    pub fn project_settings(&self) -> &ProjectSettings {
        &self.project
    }

    /// Applies and persists project settings, re-indexing when excludes change.
    pub fn update_project_settings(
        &mut self,
        update: impl FnOnce(&mut ProjectSettings),
        cx: &mut Context<Self>,
    ) {
        let before = self.project.clone();
        update(&mut self.project);
        if self.project == before {
            return;
        }
        if let Err(err) = self.project.save(&self.root) {
            eprintln!("saving project settings: {err:#}");
        }
        if self.project.exclude != before.exclude {
            self.reindex(cx);
        }
        cx.notify();
    }

    fn project_name(&self) -> String {
        if self.light {
            return "LightEdit".into();
        }
        self.root
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned())
    }

    fn tree_filter(cx: &App) -> project_tree::TreeFilter {
        project_tree::TreeFilter {
            show_power_idea_dir: cx.global::<AppConfig>().0.show_power_idea_dir,
        }
    }

    fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        let items = project_tree::build_items(&self.root, "", &self.expanded, self.tree_filter);
        let root = self.root.clone();
        self.tree_selection.retain(|rel| root.join(rel).exists());
        let cursor = self.tree_cursor.clone();
        // `set_items` drops the tree's own selection; keep the keyboard cursor in place.
        self.tree.update(cx, |tree, cx| {
            tree.set_items(items, cx);
            let ix = cursor.and_then(|id| tree.index_of(&id.into()));
            tree.set_selected_index(ix, cx);
        });
    }

    fn notify_error(&self, message: String, window: &mut Window, cx: &mut App) {
        window.push_notification(Notification::error(message), cx);
    }

    /// Runs a palette-selected action once focus is back in the workspace.
    pub fn dispatch_deferred(
        &mut self,
        action: Box<dyn Action>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.active() {
            Some(tab) => tab.state.update(cx, |state, cx| state.focus(window, cx)),
            None => self.focus_handle.focus(window, cx),
        }
        let workspace = self.focus_handle.clone();
        window.defer(cx, move |window, cx| {
            // The active editor may be off screen (a Markdown tab showing only its preview).
            // gpui dispatches from an unrendered focus at the window root, which never reaches
            // the workspace's handlers, so Push… from the Branches popup silently did nothing.
            if !workspace.contains_focused(window, cx) {
                workspace.focus(window, cx);
            }
            window.dispatch_action(action, cx);
        });
    }

    fn open_palette(&mut self, mode: PaletteMode, window: &mut Window, cx: &mut Context<Self>) {
        let mut source = self.palette_source(cx);
        // Like JetBrains, the current file is listed last in Recent Files.
        if mode == PaletteMode::RecentFiles && !source.recent_files.is_empty() {
            source.recent_files.rotate_left(1);
        }
        Palette::open(mode, source, window, cx);
    }

    fn palette_source(&self, cx: &Context<Self>) -> PaletteSource {
        PaletteSource {
            workspace: cx.entity().downgrade(),
            root: self.root.clone(),
            index: self.index.clone(),
            recent_files: self.recent_files.clone(),
            recent_projects: cx.global::<AppConfig>().0.recent_projects.clone(),
            exclude: self.project.exclude.clone(),
            locations: Vec::new(),
            symbol_search: None,
            run_configs: Vec::new(),
            choices: Vec::new(),
            on_choice: None,
            placeholder: None,
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for notice in std::mem::take(&mut self.pending_notices) {
            notice.show(window, cx);
        }
        let (background, foreground) = (cx.theme().background, cx.theme().foreground);
        let svg = self.active_svg_image(cx);
        let content = match self.active_tab.and_then(|ix| self.tabs.get(ix)) {
            Some(CenterTab::Editor(tab)) => Some(
                v_flex()
                    .size_full()
                    .children(self.render_language_hint(tab, cx))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .child(self.render_editor_area(tab, svg, cx)),
                    )
                    .into_any_element(),
            ),
            Some(CenterTab::Image(tab)) => Some(self.render_image_tab(tab, cx)),
            Some(CenterTab::Diff(tab)) => Some(
                v_flex()
                    .size_full()
                    .child(self.render_diff_toolbar(tab, cx))
                    .child(
                        div().flex_1().overflow_hidden().child(
                            self.with_hunk_arrows(
                                tab,
                                Diff::new(&tab.state).line_number(true).syntax_highlight(true),
                                cx,
                            )
                            .size_full(),
                        ),
                    )
                    .into_any_element(),
            ),
            Some(CenterTab::Console { console, .. }) => Some(console.clone().into_any_element()),
            Some(CenterTab::Errors(view)) => Some(view.clone().into_any_element()),
            Some(CenterTab::Ci(view)) => Some(view.clone().into_any_element()),
            Some(CenterTab::Revision(tab)) => Some(self.render_revision_tab(tab, cx)),
            Some(CenterTab::Conflicts) => Some(self.render_conflicts_tab(cx)),
            Some(CenterTab::Settings) => Some(
                div()
                    .size_full()
                    .child(crate::settings::render(
                        cx.entity().downgrade(),
                        self.settings_target,
                        cx,
                    ))
                    .into_any_element(),
            ),
            None => None,
        };
        let center = match content {
            Some(content) => v_flex()
                .size_full()
                .child(self.render_tabs(cx))
                .child(div().flex_1().overflow_hidden().child(content))
                .into_any_element(),
            None => self.render_empty_state(window, cx).into_any_element(),
        };

        let mut body = h_resizable("workspace");
        if self.show_project_view {
            body = body.child(
                resizable_panel()
                    .size(px(260.))
                    .size_range(px(160.)..px(600.))
                    .fixed()
                    .child(self.render_sidebar(cx)),
            );
        }
        let bottom = match self.bottom_panel {
            _ if !self.show_bottom => None,
            BottomPanel::Terminal if !self.terminals.is_empty() => {
                Some(self.render_terminal_panel(cx).into_any_element())
            }
            BottomPanel::GitLog => self.render_git_log(cx),
            BottomPanel::Usages => self.render_usages(cx),
            BottomPanel::Debug => self.render_debug_panel(cx),
            BottomPanel::Terminal => None,
        };
        let with_bottom = |top: AnyElement, bottom: AnyElement| {
            v_resizable("center")
                .child(resizable_panel().child(top))
                .child(
                    resizable_panel()
                        .size(px(280.))
                        .size_range(px(80.)..px(1600.))
                        .child(bottom),
                )
                .into_any_element()
        };
        // The right sidebar is a column beside the left sidebar + editor row, so a full-width
        // bottom panel runs under both sidebars (and a narrow one stays under the editor).
        let right = self
            .right_panel
            .map(|panel| self.render_right_column(panel, cx).into_any_element());
        let with_right = move |main: AnyElement| match right {
            Some(right) => h_flex()
                .size_full()
                // `min_w_0`: the editor shrinks for the right sidebar instead of pushing it out.
                .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(main))
                .child(right)
                .into_any_element(),
            None => main,
        };
        let body = match bottom {
            Some(bottom) if cx.global::<AppConfig>().0.bottom_panel_full_width => with_bottom(
                with_right(body.child(resizable_panel().child(center)).into_any_element()),
                bottom,
            ),
            Some(bottom) => with_right(
                body.child(resizable_panel().child(with_bottom(center, bottom)))
                    .into_any_element(),
            ),
            None => with_right(body.child(resizable_panel().child(center)).into_any_element()),
        };

        let root = v_flex()
            .key_context(WORKSPACE_CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(background)
            .text_color(foreground)
            .child(self.render_title_bar(window, cx))
            .children(self.render_window_tabs(window, cx))
            .child(
                h_flex()
                    .flex_1()
                    .overflow_hidden()
                    .child(self.render_activity_bar(cx))
                    .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(body))
                    .child(self.render_right_activity_bar(cx)),
            )
            .child(self.render_status_bar(cx));
        self.register_actions(root, cx)
    }
}
