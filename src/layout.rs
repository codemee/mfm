//! 窗格放大／還原。
//!
//! 放大時把該窗格的頁籤搬到一個只有單一窗格的 `DockState` 顯示；原本的版面原封不動留著
//! （只有那個窗格暫時沒有頁籤），還原時再搬回去。

use egui_dock::{DockState, NodeIndex, NodePath, SurfaceIndex, TabIndex};

use crate::tab::Tab;

/// 回傳只含 `leaf` 頁籤的版面。只有一個窗格時沒有放大的必要，回傳 `None`。
pub fn zoom(full: &mut DockState<Tab>, leaf: NodePath) -> Option<DockState<Tab>> {
    if full.iter_leaves().count() < 2 {
        return None;
    }
    let source = full.leaf_mut(leaf).ok()?;
    let active = source.active;
    let mut zoomed = DockState::new(std::mem::take(&mut source.tabs));
    let root = NodePath {
        surface: SurfaceIndex::main(),
        node: NodeIndex::root(),
    };
    if let Ok(target) = zoomed.leaf_mut(root) {
        target.active = active;
    }
    zoomed.set_focused_node_and_surface(root);
    Some(zoomed)
}

/// 把放大中的頁籤搬回 `leaf`；頁籤全被關掉時移除該窗格。
pub fn unzoom(mut zoomed: DockState<Tab>, full: &mut DockState<Tab>, leaf: NodePath) {
    let mut tabs = Vec::new();
    let mut active = 0;
    for (_, source) in zoomed.iter_leaves_mut() {
        active = source.active.0;
        tabs.append(&mut source.tabs);
    }
    if tabs.is_empty() {
        full.remove_leaf(leaf);
    } else if let Ok(target) = full.leaf_mut(leaf) {
        target.active = TabIndex(active.min(tabs.len() - 1));
        target.tabs = tabs;
        full.set_focused_node_and_surface(leaf);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn two_panes() -> (DockState<Tab>, NodePath) {
        let mut dock = DockState::new(vec![Tab::new("a".into()), Tab::new("b".into())]);
        let [_, right] =
            dock.main_surface_mut()
                .split_right(NodeIndex::root(), 0.5, vec![Tab::new("c".into())]);
        let right = NodePath {
            surface: SurfaceIndex::main(),
            node: right,
        };
        (dock, right)
    }

    fn paths(dock: &DockState<Tab>) -> Vec<PathBuf> {
        dock.iter_all_tabs().map(|(_, t)| t.path.clone()).collect()
    }

    #[test]
    fn zoom_and_restore() {
        let (mut full, right) = two_panes();
        let before = paths(&full);
        let zoomed = zoom(&mut full, right).unwrap();
        assert_eq!(paths(&zoomed), [PathBuf::from("c")]);
        unzoom(zoomed, &mut full, right);
        assert_eq!(paths(&full), before);
    }

    #[test]
    fn closing_every_zoomed_tab_removes_the_pane() {
        let (mut full, right) = two_panes();
        let mut zoomed = zoom(&mut full, right).unwrap();
        zoomed.retain_tabs(|_| false);
        unzoom(zoomed, &mut full, right);
        assert_eq!(full.iter_leaves().count(), 1);
        assert_eq!(paths(&full).len(), 2);
    }

    #[test]
    fn single_pane_does_not_zoom() {
        let mut full = DockState::new(vec![Tab::new("a".into())]);
        let root = NodePath {
            surface: SurfaceIndex::main(),
            node: NodeIndex::root(),
        };
        assert!(zoom(&mut full, root).is_none());
    }
}
