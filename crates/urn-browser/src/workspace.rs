// SPDX-License-Identifier: MPL-2.0
//! Pure workspace tab selection and overflow policy. No renderer handles.

pub const WORKSPACES: [&str; 3] = ["Personal", "Work", "Research"];
pub const FIRST_TAB_COMMAND: u16 = 1000;
pub const LAST_TAB_COMMAND: u16 = 60000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabMeta {
    pub command: u16,
    pub workspace: usize,
    pub pinned: bool,
}

/// Fixed-width strip window, with pinned tabs first and the selected tab
/// always visible. Full tab selection remains available through the picker.
pub fn visible_tabs(
    tabs: &[TabMeta],
    workspace: usize,
    selected: Option<u16>,
    capacity: usize,
) -> Vec<u16> {
    if capacity == 0 {
        return Vec::new();
    }
    let mut ordered: Vec<_> = tabs
        .iter()
        .filter(|tab| tab.workspace == workspace)
        .collect();
    ordered.sort_by_key(|tab| !tab.pinned);
    let start = ordered
        .iter()
        .position(|tab| Some(tab.command) == selected)
        .map_or(0, |index| (index + 1).saturating_sub(capacity));
    ordered
        .into_iter()
        .skip(start)
        .take(capacity)
        .map(|tab| tab.command)
        .collect()
}

pub fn cycle(tabs: &[TabMeta], workspace: usize, selected: u16, reverse: bool) -> Option<u16> {
    let ids: Vec<_> = tabs
        .iter()
        .filter(|tab| tab.workspace == workspace)
        .map(|tab| tab.command)
        .collect();
    let index = ids.iter().position(|id| *id == selected)?;
    let next = if reverse {
        (index + ids.len() - 1) % ids.len()
    } else {
        (index + 1) % ids.len()
    };
    Some(ids[next])
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tab(command: u16, workspace: usize, pinned: bool) -> TabMeta {
        TabMeta {
            command,
            workspace,
            pinned,
        }
    }

    #[test]
    fn strip_filters_workspaces_and_keeps_selection_visible() {
        let tabs = [
            tab(1, 0, false),
            tab(2, 1, false),
            tab(3, 0, true),
            tab(4, 0, false),
            tab(5, 0, false),
        ];
        assert_eq!(visible_tabs(&tabs, 0, Some(1), 2), vec![3, 1]);
        assert_eq!(visible_tabs(&tabs, 0, Some(5), 2), vec![4, 5]);
        assert_eq!(visible_tabs(&tabs, 1, None, 4), vec![2]);
        assert!(visible_tabs(&tabs, 0, Some(5), 0).is_empty());
    }

    #[test]
    fn cycle_never_crosses_workspace_boundaries() {
        let tabs = [tab(1, 0, false), tab(2, 1, false), tab(3, 0, false)];
        assert_eq!(cycle(&tabs, 0, 1, false), Some(3));
        assert_eq!(cycle(&tabs, 0, 1, true), Some(3));
        assert_eq!(cycle(&tabs, 0, 3, false), Some(1));
        assert_eq!(cycle(&tabs, 1, 2, false), Some(2));
        assert_eq!(cycle(&tabs, 1, 1, false), None);
    }
}
