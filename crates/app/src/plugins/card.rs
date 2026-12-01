//! One plugin card: monogram, badges, status, texts, review warning and actions.

use claude_integration::plugins::{Entry, Kind, Source, Status, Tier, commands};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::skeleton::Skeleton;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::*;

use super::{dialogs, state};
use crate::style::lucide;
use crate::workspace::Workspace;

/// Icons used on cards (checked by the page's asset test).
#[cfg(test)]
pub(super) const ICONS: [&str; 7] = [
    "circle-check",
    "circle-arrow-up",
    "triangle-alert",
    "copy",
    "external-link",
    "download",
    "trash",
];

pub(super) fn card(
    prefix: &'static str,
    entry: &Entry,
    status: Option<Status>,
    workspace: &WeakEntity<Workspace>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let installed = status.as_ref().is_some_and(Status::is_installed);
    let essential_missing = entry.tier == Tier::Essential && entry.kind == Kind::Plugin && !installed;
    let (border, background) = if installed {
        (theme.success.opacity(0.45), theme.success.opacity(0.03))
    } else if essential_missing {
        (theme.primary.opacity(0.45), theme.primary.opacity(0.04))
    } else {
        (theme.border, theme.background)
    };
    let hover_border = theme.primary.opacity(0.7);
    v_flex()
        .id(SharedString::from(format!("{prefix}-{}", entry.id)))
        // Grid cells grow to their content otherwise; long text must wrap inside the card.
        .min_w_0()
        .overflow_hidden()
        .gap_2()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(border)
        .bg(background)
        .hover(move |style| style.border_color(hover_border))
        .child(top_row(entry, status.as_ref(), cx))
        .child(div().text_sm().line_clamp(2).child(entry.description.clone()))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("Why it matters: {}", entry.why_it_matters)),
        )
        .children((!entry.requires.is_empty()).then(|| {
            h_flex().child(
                Tag::secondary()
                    .xsmall()
                    .outline()
                    .child(format!("Requires {}", entry.requires)),
            )
        }))
        .children(entry.source.needs_review().then(|| review_warning(cx)))
        .children(commands::install(entry).map(|command| {
            div()
                .text_xs()
                .font_family(cx.theme().mono_font_family.clone())
                .text_color(theme.muted_foreground)
                .text_ellipsis()
                .child(command)
        }))
        .child(div().flex_1())
        .child(actions(prefix, entry, status.as_ref(), workspace, cx))
        .into_any_element()
}

fn top_row(entry: &Entry, status: Option<&Status>, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .gap_3()
        .items_start()
        .child(monogram(&entry.name, cx))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_ellipsis()
                        .child(entry.name.clone()),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .child(source_tag(entry.source))
                        .child(tier_tag(entry.tier)),
                ),
        )
        .child(status_pill(entry, status, cx).text_color(theme.foreground))
}

/// Two letters on a tinted square.
fn monogram(name: &str, cx: &App) -> Div {
    let theme = cx.theme();
    let letters: String = name
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|word| word.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    div()
        .flex_none()
        .size_9()
        .rounded_md()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.primary.opacity(0.12))
        .text_color(theme.primary)
        .text_sm()
        .font_weight(FontWeight::BOLD)
        .child(letters)
}

fn source_tag(source: Source) -> Tag {
    let tag = match source {
        Source::Official => Tag::primary(),
        Source::Community => Tag::secondary(),
        Source::ThirdParty => Tag::warning(),
    };
    tag.xsmall().child(source.label())
}

fn tier_tag(tier: Tier) -> Tag {
    let tag = match tier {
        Tier::Essential => Tag::primary().outline(),
        Tier::Recommended => Tag::secondary(),
        Tier::NiceToHave => Tag::secondary().outline(),
    };
    tag.xsmall().child(tier.label())
}

fn status_pill(entry: &Entry, status: Option<&Status>, cx: &App) -> Div {
    let theme = cx.theme();
    let pill = |icon: Option<&'static str>, text: String, color: Hsla| {
        h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded_full()
            .text_xs()
            .bg(color.opacity(0.12))
            .text_color(color)
            .children(icon.map(|name| lucide(name).xsmall()))
            .child(text)
    };
    if entry.kind == Kind::Guide {
        return pill(None, "Guide".into(), theme.muted_foreground);
    }
    match status {
        None => h_flex().child(Skeleton::new().h_5().w_20().rounded_full()),
        Some(Status::NotInstalled) => pill(None, "Not installed".into(), theme.muted_foreground),
        Some(Status::Installed { enabled, scope, .. }) => {
            let text = match (*enabled, scope.as_str()) {
                (false, _) => "Installed · disabled".to_string(),
                (true, "user") => "Installed".to_string(),
                (true, scope) => format!("Installed · {scope}"),
            };
            pill(Some("circle-check"), text, theme.success)
        }
        Some(Status::UpdateAvailable { latest, .. }) => {
            pill(Some("circle-arrow-up"), format!("Update {latest}"), theme.warning)
        }
    }
}

fn review_warning(cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .gap_1p5()
        .items_start()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(theme.warning.opacity(0.08))
        .text_xs()
        .text_color(theme.warning)
        .child(lucide("triangle-alert").xsmall().flex_none().mt_0p5())
        // Without a flexible, shrinkable box the text keeps one line and runs past the card.
        .child(div().flex_1().min_w_0().child(
            "Not written by Anthropic. Plugins can run hooks and MCP servers with your permissions; review before installing.",
        ))
}

fn actions(
    prefix: &'static str,
    entry: &Entry,
    status: Option<&Status>,
    workspace: &WeakEntity<Workspace>,
    cx: &App,
) -> Div {
    let id = |action: &str| SharedString::from(format!("{prefix}-{}-{action}", entry.id));
    let busy = entry.plugin_id().is_some_and(|pid| state(cx).busy.contains(&pid));
    let homepage = entry.homepage_url.clone();
    let mut row = h_flex().gap_1p5().items_center();
    if let (Some(command), Some(plugin_id)) = (commands::install(entry), entry.plugin_id()) {
        let ws = workspace.clone();
        let main = match status {
            None => Button::new(id("wait")).small().label("Install").disabled(true),
            Some(Status::NotInstalled) => {
                let entry = entry.clone();
                Button::new(id("install"))
                    .small()
                    .primary()
                    .icon(lucide("download"))
                    .label("Install")
                    .loading(busy)
                    .on_click(move |_, window, cx| dialogs::install(&ws, &entry, window, cx))
            }
            Some(Status::UpdateAvailable { .. }) => {
                let plugin_id = plugin_id.clone();
                Button::new(id("update"))
                    .small()
                    .primary()
                    .icon(lucide("circle-arrow-up"))
                    .label("Update")
                    .loading(busy)
                    .on_click(move |_, window, cx| dialogs::update(&ws, &plugin_id, window, cx))
            }
            Some(Status::Installed { .. }) => {
                let scope = status.and_then(Status::scope).unwrap_or("user").to_string();
                let plugin_id = plugin_id.clone();
                Button::new(id("uninstall"))
                    .small()
                    .ghost()
                    .danger()
                    .icon(lucide("trash"))
                    .label("Uninstall")
                    .loading(busy)
                    .on_click(move |_, window, cx| {
                        dialogs::uninstall(&ws, &plugin_id, &scope, window, cx);
                    })
            }
        };
        row = row.child(main).child(
            Button::new(id("copy"))
                .small()
                .ghost()
                .icon(lucide("copy"))
                .tooltip("Copy install command")
                .on_click(move |_, window, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                    window.push_notification(Notification::success("Install command copied"), cx);
                }),
        );
    }
    row.child(div().flex_1()).child(
        Button::new(id("homepage"))
            .small()
            .ghost()
            .icon(lucide("external-link"))
            .label("Homepage")
            .on_click(move |_, _, cx| cx.open_url(&homepage)),
    )
}
