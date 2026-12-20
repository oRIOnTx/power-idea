//! macOS notifications for finished runs while the IDE is in the background. From the app
//! bundle they go through gpui's `UNUserNotificationCenter` (the app's icon, a click opens
//! the project); dev builds outside a bundle cannot use it and fall back to `osascript`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gpui_kit::*;

use crate::actions::ShowGitHubActions;
use crate::workspace::Workspaces;

/// Prefix of the tags of CI notifications, so a click is routed only for ours.
const TAG_PREFIX: &str = "ci\u{1f}";

/// Shows a system notification; failures are silent (a notification is a courtesy).
pub fn os_notification(root: &Path, run_id: u64, title: &str, body: &str, failed: bool, cx: &App) {
    if cx.app_path().is_err() {
        return osascript_notification(title, body, failed);
    }
    cx.show_system_notification(SystemNotification {
        tag: notification_tag(root, run_id).into(),
        title: title.to_string().into(),
        body: body.to_string().into(),
        actions: Vec::new(),
    });
}

/// Routes clicks on CI notifications to their project window's GitHub Actions tab.
pub fn init(cx: &App) {
    cx.on_system_notification_response(|response, cx| {
        let Some(root) = tag_root(&response.tag) else {
            return;
        };
        cx.activate(true);
        let window = Workspaces::live(cx)
            .into_iter()
            .find(|(_, ws)| !ws.read(cx).is_light() && ws.read(cx).root() == &root)
            .map(|(handle, _)| handle);
        // Deferred: the response may arrive while another window is being updated.
        if let Some(window) = window {
            cx.defer(move |cx| {
                window
                    .update(cx, |_, window, cx| {
                        window.activate_window();
                        window.dispatch_action(Box::new(ShowGitHubActions), cx);
                    })
                    .ok();
            });
        }
    });
}

/// One tag per run, so a newer notification for the same run replaces the older one.
fn notification_tag(root: &Path, run_id: u64) -> String {
    format!("{TAG_PREFIX}{run_id}\u{1f}{}", root.display())
}

/// The project root a CI notification tag points at.
fn tag_root(tag: &str) -> Option<PathBuf> {
    let rest = tag.strip_prefix(TAG_PREFIX)?;
    let (_run, root) = rest.split_once('\u{1f}')?;
    Some(PathBuf::from(root))
}

fn osascript_notification(title: &str, body: &str, failed: bool) {
    let sound = if failed { " sound name \"Basso\"" } else { "" };
    let script = format!(
        "display notification {} with title \"Power IDEA\" subtitle {}{sound}",
        applescript_string(body),
        applescript_string(title),
    );
    let _ = Command::new("osascript")
        .args(["-e", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// An AppleScript string literal: quotes and backslashes escaped, control characters dropped.
fn applescript_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{applescript_string, notification_tag, tag_root};

    #[test]
    fn quotes_applescript_strings() {
        assert_eq!(applescript_string("CI #1 failed"), "\"CI #1 failed\"");
        assert_eq!(
            applescript_string("say \"hi\" \\ bye\nnow"),
            "\"say \\\"hi\\\" \\\\ bye now\""
        );
    }

    #[test]
    fn tag_round_trips_the_project_root() {
        let tag = notification_tag(Path::new("/Users/me/my app"), 42);
        assert_eq!(tag_root(&tag), Some(PathBuf::from("/Users/me/my app")));
        assert_eq!(tag_root("other"), None);
    }
}
