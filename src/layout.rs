//! 窗格放大／還原，以及只顯示某個標色（或沒有標色）的頁籤。
//!
//! 放大時把該窗格的頁籤搬到一個只有單一窗格的 `DockState` 顯示；原本的版面原封不動留著
//! （只有那個窗格暫時沒有頁籤），還原時再搬回去。
//!
//! 依標色篩選時不動原本的版面：每一幀產生一份只含頁籤編號的版面拿去畫，沒有符合頁籤的窗格
//! 不佔位置；畫完把作用中頁籤、焦點與分隔線位置寫回原本的版面。

use std::collections::HashMap;

use egui_dock::{DockState, Node, NodeIndex, NodePath, SurfaceIndex, TabIndex, TabPath, Tree};

use crate::tab::{Tab, TabColor};

/// 讓作用中的頁籤與焦點都落在看得到的頁籤上。沒有任何頁籤是這個顏色時回傳 `false`。
/// `color` 為 `None` 時指沒有標色的頁籤。
pub fn focus_color(full: &mut DockState<Tab>, color: Option<TabColor>) -> bool {
    let mut first = None;
    let mut focus_ok = false;
    let focused = full.focused_leaf();
    for (path, leaf) in full.iter_leaves_mut() {
        let matches = |tab: &Tab| tab.color == color;
        let Some(found) = leaf.tabs.iter().position(matches) else {
            continue;
        };
        if !leaf.tabs.get(leaf.active.0).is_some_and(matches) {
            leaf.active = TabIndex(found);
        }
        first.get_or_insert(path);
        focus_ok |= focused == Some(path);
    }
    let Some(first) = first else {
        return false;
    };
    if !focus_ok {
        full.set_focused_node_and_surface(first);
    }
    true
}

/// 讓頁籤成為所在窗格的作用中頁籤，焦點留在原本的窗格；有改變時回傳 `true`。
pub fn activate(full: &mut DockState<Tab>, id: u64) -> bool {
    for (_, leaf) in full.iter_leaves_mut() {
        if let Some(index) = leaf.tabs.iter().position(|t| t.id == id) {
            let changed = leaf.active != TabIndex(index);
            leaf.active = TabIndex(index);
            return changed;
        }
    }
    false
}

/// 頁籤編號與它在版面中的位置。
fn positions(dock: &DockState<Tab>) -> HashMap<u64, TabPath> {
    dock.iter_all_tabs().map(|(p, t)| (t.id, p)).collect()
}

/// 只含 `color` 頁籤（以編號表示）的版面。要先呼叫 [`focus_color`] 確定有符合的頁籤。
pub fn filtered(full: &DockState<Tab>, color: Option<TabColor>) -> DockState<u64> {
    let mut view = full.map_tabs(|t| (t.id, t.color == color));
    // `filter_map_tabs` 遇到巢狀分割時會留下錯位的節點，所以逐一移除窗格
    loop {
        let hidden = view
            .iter_leaves()
            .find(|(_, leaf)| !leaf.tabs.iter().any(|t| t.1))
            .map(|(path, _)| path);
        let Some(path) = hidden else {
            break;
        };
        view.remove_leaf(path);
    }
    for (_, leaf) in view.iter_leaves_mut() {
        let active = leaf.tabs.get(leaf.active.0).copied();
        leaf.tabs.retain(|t| t.1);
        let index = leaf.tabs.iter().position(|t| Some(*t) == active);
        leaf.active = TabIndex(index.unwrap_or(0));
    }
    let mut view = view.map_tabs(|t| t.0);
    let focus = full
        .focused_leaf()
        .and_then(|p| full.leaf(p).ok())
        .and_then(|leaf| leaf.tabs.get(leaf.active.0))
        .and_then(|tab| view.find_tab(&tab.id));
    if let Some(path) = focus {
        view.set_focused_node_and_surface(path.node_path());
    }
    view
}

/// 篩選後的窗格對應到原本版面的哪個窗格。
pub fn leaf_map(view: &DockState<u64>, full: &DockState<Tab>) -> HashMap<NodePath, NodePath> {
    let positions = positions(full);
    view.iter_leaves()
        .filter_map(|(path, leaf)| Some((path, positions.get(leaf.tabs.first()?)?.node_path())))
        .collect()
}

fn first_leaf<T>(tree: &Tree<T>, mut node: NodeIndex) -> NodeIndex {
    while tree[node].is_parent() {
        node = node.left();
    }
    node
}

/// 兩個節點最近的共同上層。
fn common_parent(mut a: NodeIndex, mut b: NodeIndex) -> Option<NodeIndex> {
    while a != b {
        if a.0 > b.0 {
            a = a.parent()?;
        } else {
            b = b.parent()?;
        }
    }
    Some(a)
}

fn fraction<T>(node: &mut Node<T>) -> Option<&mut f32> {
    match node {
        Node::Vertical(split) | Node::Horizontal(split) => Some(&mut split.fraction),
        _ => None,
    }
}

/// 把篩選畫面上的操作（切換頁籤、焦點、分隔線）寫回原本的版面。
pub fn write_back(view: &mut DockState<u64>, full: &mut DockState<Tab>) {
    let positions = positions(full);
    let leaves = leaf_map(view, full);
    for (path, leaf) in view.iter_leaves() {
        let Some(home) = leaves.get(&path) else {
            continue;
        };
        let active = leaf.tabs.get(leaf.active.0).and_then(|t| positions.get(t));
        if let (Some(active), Ok(target)) = (active, full.leaf_mut(*home)) {
            target.active = active.tab;
            target.scroll = leaf.scroll;
        }
    }
    if let Some(home) = view.focused_leaf().and_then(|p| leaves.get(&p)) {
        full.set_focused_node_and_surface(*home);
    }
    // 篩選後的一條分隔線，等於兩側窗格在原本版面中最近的共同分割
    let main = |node| NodePath::new(SurfaceIndex::main(), node);
    let tree = view.main_surface_mut();
    for index in (0..tree.len()).map(NodeIndex) {
        if !tree[index].is_parent() {
            continue;
        }
        let sides =
            [index.left(), index.right()].map(|side| leaves.get(&main(first_leaf(tree, side))));
        let [Some(a), Some(b)] = sides else {
            continue;
        };
        if let Some(split) = common_parent(a.node, b.node)
            && let Some(source) = fraction(&mut tree[index])
            && let Some(target) = fraction(&mut full.main_surface_mut()[split])
        {
            *target = *source;
        }
    }
}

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

    /// `a│(b／(c│d))`：b、d 是紅色，c 是綠色，a 沒有標色。
    fn colored() -> DockState<Tab> {
        let tab = |name: &str, color| {
            let mut tab = Tab::new(name.into());
            tab.color = color;
            tab
        };
        let mut dock = DockState::new(vec![tab("a", None)]);
        let tree = dock.main_surface_mut();
        let red = Some(TabColor::Red);
        let [_, right] = tree.split_right(
            NodeIndex::root(),
            0.3,
            vec![tab("x", None), tab("b", red), tab("b2", red)],
        );
        let [_, below] = tree.split_below(right, 0.4, vec![tab("c", Some(TabColor::Green))]);
        tree.split_right(below, 0.6, vec![tab("d", red)]);
        dock
    }

    fn shown(view: &DockState<u64>, full: &DockState<Tab>) -> Vec<String> {
        let names: HashMap<u64, String> = full
            .iter_all_tabs()
            .map(|(_, t)| (t.id, t.title()))
            .collect();
        view.iter_all_tabs()
            .map(|(_, id)| names[id].clone())
            .collect()
    }

    #[test]
    fn filter_shows_one_color_across_panes() {
        let mut full = colored();
        let before = paths(&full);
        assert!(focus_color(&mut full, Some(TabColor::Red)));
        let mut view = filtered(&full, Some(TabColor::Red));
        assert_eq!(view.iter_leaves().count(), 2);
        assert_eq!(shown(&view, &full), ["b", "b2", "d"]);
        // 每個窗格都對應得到，焦點也在看得到的窗格
        let leaves = leaf_map(&view, &full);
        assert_eq!(leaves.len(), 2);
        assert!(leaves.contains_key(&view.focused_leaf().unwrap()));

        // 在篩選畫面切到 b2、拖曳分隔線，再寫回去
        for (_, leaf) in view.iter_leaves_mut() {
            leaf.active = TabIndex(leaf.tabs.len() - 1);
        }
        *fraction(&mut view.main_surface_mut()[NodeIndex::root()]).unwrap() = 0.7;
        write_back(&mut view, &mut full);
        assert_eq!(paths(&full), before);
        let active: Vec<_> = full
            .iter_leaves()
            .map(|(_, l)| l.tabs[l.active.0].title())
            .collect();
        assert!(active.contains(&"b2".to_owned()));
        // 只有 b 與 d 之間那條上下分割改變
        let mut fractions: Vec<f32> = full
            .main_surface_mut()
            .iter_mut()
            .filter_map(|n| fraction(n).copied())
            .collect();
        fractions.sort_by(f32::total_cmp);
        assert_eq!(fractions, [0.3, 0.6, 0.7]);
    }

    #[test]
    fn filter_keeps_nested_splits() {
        // 只留下右下角巢狀分割裡的窗格
        let mut full = colored();
        for (_, tab) in full.iter_all_tabs_mut() {
            let keep = matches!(tab.title().as_str(), "c" | "d");
            tab.color = keep.then_some(TabColor::Blue);
        }
        assert!(focus_color(&mut full, Some(TabColor::Blue)));
        let mut view = filtered(&full, Some(TabColor::Blue));
        assert_eq!(shown(&view, &full), ["c", "d"]);
        assert_eq!(view.iter_leaves().count(), 2);
        let root = &mut view.main_surface_mut()[NodeIndex::root()];
        assert!(root.is_horizontal());
        assert_eq!(fraction(root).copied(), Some(0.6));
    }

    #[test]
    fn filter_without_matches() {
        let mut full = colored();
        assert!(!focus_color(&mut full, Some(TabColor::Purple)));
    }

    #[test]
    fn activating_a_tab_keeps_focus() {
        let mut full = colored();
        assert!(focus_color(&mut full, None));
        let focus = full.focused_leaf();
        let (path, id) = full
            .iter_all_tabs()
            .find(|(_, t)| t.title() == "b2")
            .map(|(p, t)| (p, t.id))
            .unwrap();
        assert!(activate(&mut full, id));
        assert!(!activate(&mut full, id), "已經是作用中");
        assert_eq!(full.leaf(path.node_path()).unwrap().active, path.tab);
        assert_eq!(full.focused_leaf(), focus);
    }

    #[test]
    fn filter_uncolored_tabs() {
        let mut full = colored();
        assert!(focus_color(&mut full, None));
        let view = filtered(&full, None);
        assert_eq!(shown(&view, &full), ["a", "x"]);
        assert_eq!(view.iter_leaves().count(), 2);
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
