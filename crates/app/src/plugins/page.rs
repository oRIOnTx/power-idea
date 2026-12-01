//! The Recommended Plugins page: header (search, Starter pack, installed ring), category pills,
//! "Recommended for this project", filters and the card grid.

use std::path::PathBuf;

use claude_integration::plugins::{Catalog, Category, Entry, Query, Source, Tier, View, filter, stack};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::setting::{SettingGroup, SettingItem, SettingPage};
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::{ActiveTheme as _, IconName, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use super::{card, dialogs, state, update_query};
use crate::style::lucide;
use crate::workspace::Workspace;

/// Cards in the "Recommended for this project" strip.
const FOR_PROJECT: usize = 6;

pub fn page(workspace: WeakEntity<Workspace>) -> SettingPage {
    SettingPage::new("Recommended Plugins")
        .icon(IconName::Bot)
        .description("Plugins that make your Claude agent safer and more productive.")
        .group(
            SettingGroup::new().item(SettingItem::render(move |_, window, cx| {
                render(&workspace, window, cx)
            })),
        )
}

/// Lucide icon per view.
pub(super) fn view_icon(view: View) -> &'static str {
    match view {
        View::All => "layout-grid",
        View::Starter => "rocket",
        View::Category(category) => match category {
            Category::Security => "shield-check",
            Category::Review => "scan-search",
            Category::Testing => "flask-conical",
            Category::Lsp => "braces",
            Category::Git => "git-branch",
            Category::Frontend => "palette",
            Category::Docs => "book-open",
            Category::Build => "hammer",
        },
    }
}

fn render(workspace: &WeakEntity<Workspace>, window: &mut Window, cx: &mut App) -> AnyElement {
    let Some(root) = workspace.upgrade().map(|ws| ws.read(cx).root().clone()) else {
        return div().into_any_element();
    };
    if state(cx).snapshot.is_none() && !state(cx).detecting && state(cx).error.is_none() {
        cx.defer(super::refresh);
    }
    let catalog = match &state(cx).catalog {
        Ok(catalog) => catalog.clone(),
        Err(err) => return empty_state("The plugin catalog could not be loaded.", err, cx),
    };
    let stacks = super::stacks(&root, cx);
    let search = super::search_input(window, cx);
    let page = Page {
        workspace: workspace.clone(),
        root,
        catalog,
        stacks,
    };
    v_flex()
        .gap_4()
        .child(page.header(search, cx))
        .child(page.nav(cx))
        .children(page.for_project_strip(window, cx))
        .child(page.filters(cx))
        .child(page.grid(window, cx))
        .into_any_element()
}

struct Page {
    workspace: WeakEntity<Workspace>,
    root: PathBuf,
    catalog: Catalog,
    stacks: Vec<&'static str>,
}

impl Page {
    fn installed(&self, entry: &Entry, cx: &App) -> bool {
        super::status_of(entry, &self.root, cx).is_some_and(|s| s.is_installed())
    }

    fn header(&self, search: Entity<InputState>, cx: &App) -> Div {
        let theme = cx.theme();
        let total = self.catalog.installable().count();
        let installed = self
            .catalog
            .installable()
            .filter(|e| self.installed(e, cx))
            .count();
        let state = state(cx);
        let ring = if state.snapshot.is_some() {
            #[allow(clippy::cast_precision_loss)] // reason: counts of a few dozen plugins.
            let percent = installed as f32 * 100. / total.max(1) as f32;
            ProgressCircle::new("plugins-installed")
                .value(percent)
                .color(theme.success)
                .size_6()
                .into_any_element()
        } else {
            ProgressCircle::new("plugins-detecting")
                .loading(true)
                .size_6()
                .into_any_element()
        };
        let counter = if state.snapshot.is_some() {
            format!("{installed} of {total} installed")
        } else {
            "Detecting…".to_string()
        };
        let (starter_ws, starter_root) = (self.workspace.clone(), self.root.clone());
        h_flex()
            .gap_3()
            .flex_wrap()
            .child(
                div().flex_1().min_w(px(220.)).child(
                    Input::new(&search)
                        .prefix(lucide("search").small())
                        .cleanable(true),
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(ring)
                    .child(counter),
            )
            .child(
                Button::new("plugins-refresh")
                    .small()
                    .ghost()
                    .icon(lucide("refresh-cw"))
                    .tooltip("Detect installed plugins again")
                    .loading(state.detecting)
                    .on_click(|_, _, cx| super::refresh(cx)),
            )
            .child(
                Button::new("plugins-starter")
                    .small()
                    .primary()
                    .icon(lucide("rocket"))
                    .label("Install Starter pack")
                    .on_click(move |_, window, cx| {
                        dialogs::starter_pack(&starter_ws, &starter_root, window, cx);
                    }),
            )
            .children(state.error.clone().map(|error| {
                div()
                    .w_full()
                    .text_sm()
                    .text_color(theme.danger)
                    .child(format!("⚠ {error}"))
            }))
    }

    fn nav(&self, cx: &App) -> Div {
        let selected = state(cx).query.view;
        let views = [View::All, View::Starter]
            .into_iter()
            .chain(Category::ALL.into_iter().map(View::Category));
        h_flex()
            .gap_1p5()
            .flex_wrap()
            .children(views.enumerate().map(|(ix, view)| {
                let count = filter::count(&self.catalog, view);
                pill(("plugins-view", ix), view, count, view == selected, cx)
            }))
    }

    fn for_project_strip(&self, window: &Window, cx: &App) -> Option<Div> {
        let query = &state(cx).query;
        if self.stacks.is_empty() || query.view != View::All || query.is_narrowed() {
            return None;
        }
        let picks = filter::for_project(
            &self.catalog,
            &self.stacks,
            |e| self.installed(e, cx),
            FOR_PROJECT,
        );
        if picks.is_empty() {
            return None;
        }
        let stacks: Vec<&str> = self.stacks.iter().map(|s| stack::label(s)).collect();
        Some(
            v_flex()
                .gap_2()
                .child(section_title(
                    "sparkles",
                    "Recommended for this project",
                    &stacks.join(" · "),
                    cx,
                ))
                .child(self.cards("plugins-project", &picks, window, cx)),
        )
    }

    fn filters(&self, cx: &App) -> Div {
        let query = state(cx).query.clone();
        let tiers = std::iter::once(None).chain(Tier::ALL.map(Some));
        let sources = std::iter::once(None).chain(Source::ALL.map(Some));
        let theme = cx.theme();
        h_flex()
            .gap_4()
            .flex_wrap()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(segment(
                "Tier",
                tiers.enumerate().map(|(ix, tier)| {
                    let label = tier.map_or("Any", Tier::label);
                    chip(("tier", ix), label, query.tier == tier, move |q| q.tier = tier)
                }),
            ))
            .child(segment(
                "Source",
                sources.enumerate().map(|(ix, source)| {
                    let label = source.map_or("Any", Source::label);
                    chip(("source", ix), label, query.source == source, move |q| {
                        q.source = source;
                    })
                }),
            ))
            .child(segment(
                "Status",
                [
                    (None, "Any"),
                    (Some(true), "Installed"),
                    (Some(false), "Not installed"),
                ]
                .into_iter()
                .enumerate()
                .map(|(ix, (installed, label))| {
                    chip(("installed", ix), label, query.installed == installed, move |q| {
                        q.installed = installed;
                    })
                }),
            ))
    }

    fn grid(&self, window: &Window, cx: &App) -> AnyElement {
        let state = state(cx);
        let query = state.query.clone();
        if state.snapshot.is_none() && state.detecting {
            return skeletons(columns(window), cx);
        }
        let entries = filter::filter(&self.catalog, &query, |e| self.installed(e, cx));
        if entries.is_empty() {
            let hint = if query.is_narrowed() {
                "Nothing matches the search and filters. Clear them to see every plugin."
            } else {
                "This view has no plugins yet."
            };
            return empty_state("No plugins", hint, cx);
        }
        v_flex()
            .gap_2()
            .child(section_title(
                view_icon(query.view),
                query.view.label(),
                &format!("{}", entries.len()),
                cx,
            ))
            .child(self.cards("plugins-grid", &entries, window, cx))
            .into_any_element()
    }

    fn cards(&self, id: &'static str, entries: &[&Entry], window: &Window, cx: &App) -> Div {
        div()
            .grid()
            .grid_cols(columns(window))
            .gap_3()
            .children(entries.iter().map(|entry| {
                let status = super::status_of(entry, &self.root, cx);
                card::card(id, entry, status, &self.workspace, cx)
            }))
    }
}

/// 1–3 columns from the window width (the settings sidebar takes ~260 px).
fn columns(window: &Window) -> u16 {
    match f32::from(window.viewport_size().width) {
        w if w >= 1500. => 3,
        w if w >= 900. => 2,
        _ => 1,
    }
}

fn pill(id: impl Into<ElementId>, view: View, count: usize, selected: bool, cx: &App) -> Button {
    let theme = cx.theme();
    let label = format!("{}  {count}", view.label());
    let button = Button::new(id)
        .small()
        .icon(lucide(view_icon(view)))
        .label(label)
        .selected(selected)
        .on_click(move |_, _, cx| update_query(cx, |q| q.view = view));
    if selected {
        button.primary()
    } else {
        button.ghost().text_color(theme.foreground)
    }
}

fn chip(
    id: (&'static str, usize),
    label: &'static str,
    selected: bool,
    set: impl Fn(&mut Query) + 'static,
) -> Button {
    let button = Button::new(id).xsmall().label(label).selected(selected);
    let button = if selected {
        button.outline()
    } else {
        button.ghost()
    };
    button.on_click(move |_, _, cx| update_query(cx, &set))
}

fn segment(title: &'static str, chips: impl Iterator<Item = Button>) -> Div {
    h_flex().gap_1().child(div().mr_1().child(title)).children(chips)
}

fn section_title(icon: &'static str, title: &str, note: &str, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .gap_2()
        .child(lucide(icon).small().text_color(theme.primary))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.to_string()),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(note.to_string()),
        )
}

fn skeletons(columns: u16, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .grid()
        .grid_cols(columns)
        .gap_3()
        .children((0..usize::from(columns) * 2).map(|_| {
            v_flex()
                .gap_2()
                .p_4()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .gap_2()
                        .child(Skeleton::new().size_8().rounded_md())
                        .child(Skeleton::new().h_4().w_32()),
                )
                .child(Skeleton::new().h_3().w_full())
                .child(Skeleton::new().h_3().w_2_3())
        }))
        .into_any_element()
}

fn empty_state(title: &str, hint: &str, cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .items_center()
        .gap_2()
        .py_10()
        .child(
            lucide("package-search")
                .size_8()
                .text_color(theme.muted_foreground),
        )
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title.to_string()))
        .child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(hint.to_string()),
        )
        .into_any_element()
}

/// Every icon the page draws, for the asset test.
#[cfg(test)]
pub(super) fn icon_names() -> Vec<&'static str> {
    let mut names: Vec<&str> = [View::All, View::Starter]
        .into_iter()
        .chain(Category::ALL.into_iter().map(View::Category))
        .map(view_icon)
        .collect();
    names.extend(["search", "refresh-cw", "rocket", "sparkles", "package-search"]);
    names.extend(card::ICONS);
    names
}

#[cfg(test)]
mod tests {
    use gpui_kit::AssetSource as _;

    #[test]
    fn every_icon_exists() {
        for name in super::icon_names() {
            let path = format!("icons/{name}.svg");
            assert!(crate::assets::Assets.load(&path).unwrap().is_some(), "{path}");
        }
    }
}
