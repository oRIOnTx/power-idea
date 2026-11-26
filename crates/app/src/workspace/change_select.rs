//! Commit tool window row selection: ⌘ / ⇧ clicks pick several changes, whose
//! checkboxes then toggle together and which Commit (⌘K) includes in one go.

use std::collections::HashSet;

use gpui_kit::*;
use vcs::{ChangeKind, FileChange};

use super::Workspace;

/// Change groups of the Commit panel, top to bottom.
pub(super) const GROUPS: [&str; 3] = ["Conflicts", "Changes", "Unversioned Files"];

/// The group a change is listed under.
pub(super) fn group_of(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Conflicted => GROUPS[0],
        ChangeKind::Untracked => GROUPS[2],
        _ => GROUPS[1],
    }
}

/// Paths in the order the panel shows them, without rows of collapsed groups.
pub(super) fn visible_change_paths(changes: &[FileChange], collapsed: &HashSet<&'static str>) -> Vec<String> {
    GROUPS
        .iter()
        .filter(|group| !collapsed.contains(*group))
        .flat_map(|group| changes.iter().filter(move |c| group_of(c.kind) == *group))
        .map(|c| c.path.clone())
        .collect()
}

impl Workspace {
    /// A plain click selects the row and shows its diff; ⌘ toggles it and ⇧ selects a range.
    pub(super) fn click_change_row(
        &mut self,
        change: &FileChange,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(git) = self.git.as_mut() else { return };
        if modifiers.platform {
            git.selection.toggle(&change.path);
        } else if modifiers.shift {
            let visible = visible_change_paths(&git.status.changes, &git.collapsed);
            git.selection.extend_to(&change.path, &visible);
        } else {
            git.selection.select_only(&change.path);
            self.open_change_diff(change.clone(), window, cx);
        }
        cx.notify();
    }

    /// A checkbox on a selected row applies to every selected row.
    pub(super) fn check_change_row(&mut self, path: String, checked: bool, cx: &mut Context<Self>) {
        let paths = match &self.git {
            Some(git) if git.selection.contains(&path) => git.selection.paths.clone(),
            _ => vec![path],
        };
        self.set_checked(paths, checked, cx);
    }

    /// Commit (⌘K) with several rows selected includes exactly those rows.
    pub(super) fn include_selected_changes(&mut self, cx: &mut Context<Self>) {
        let Some(git) = self.git.as_mut() else { return };
        if git.selection.paths.len() < 2 {
            return;
        }
        git.checked = git.selection.paths.iter().cloned().collect();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use vcs::{ChangeKind, FileChange};

    use super::visible_change_paths;

    fn change(path: &str, kind: ChangeKind) -> FileChange {
        FileChange {
            path: path.to_string(),
            orig_path: None,
            kind,
            staged: false,
        }
    }

    #[test]
    fn orders_rows_by_group_and_skips_collapsed_ones() {
        let changes = vec![
            change("new.rs", ChangeKind::Untracked),
            change("a.rs", ChangeKind::Modified),
            change("c.rs", ChangeKind::Conflicted),
            change("d.rs", ChangeKind::Deleted),
        ];
        let all = visible_change_paths(&changes, &HashSet::new());
        assert_eq!(all, ["c.rs", "a.rs", "d.rs", "new.rs"]);

        let collapsed = HashSet::from(["Changes"]);
        assert_eq!(visible_change_paths(&changes, &collapsed), ["c.rs", "new.rs"]);
    }
}
