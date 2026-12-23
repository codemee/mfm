//! 按住滑鼠拉出方框，一次選取多個項目。
//!
//! 起點的垂直座標記在「內容座標」（相對第一列頂端），拖曳中捲動也不會跑掉。

use std::collections::HashSet;
use std::path::PathBuf;

use eframe::egui::{self, CornerRadius, Pos2, Rect, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::tab::Tab;

pub struct Marquee {
    /// `x` 為螢幕座標，`y` 為內容座標。
    start: Pos2,
    /// 按住 `Ctrl` 或 `Shift` 開始時保留的原有選取。
    base: HashSet<PathBuf>,
    /// 最後一次看到的游標位置；游標位置暫時消失時沿用。
    last: Pos2,
}

/// 開始框選。`top` 是內容第一列目前的螢幕高度。
pub fn begin(ui: &Ui, tab: &mut Tab, top: f32) {
    let (origin, keep) = ui.input(|i| {
        (
            i.pointer.press_origin(),
            i.modifiers.command || i.modifiers.shift,
        )
    });
    let Some(origin) = origin else {
        return;
    };
    let base = if keep {
        tab.selected.clone()
    } else {
        HashSet::new()
    };
    tab.selected = base.clone();
    tab.marquee = Some(Marquee {
        start: pos2(origin.x, origin.y - top),
        base,
        last: origin,
    });
}

/// 拖到清單上下緣外面時自動捲動。必須在捲動區域內呼叫。
pub fn auto_scroll(ui: &Ui, tab: &Tab, area: Rect) {
    if tab.marquee.is_none() {
        return;
    }
    let Some(pointer) = ui.input(|i| i.pointer.latest_pos()) else {
        return;
    };
    let delta = if pointer.y < area.top() {
        (area.top() - pointer.y).min(30.0)
    } else if pointer.y > area.bottom() {
        (area.bottom() - pointer.y).max(-30.0)
    } else {
        return;
    };
    ui.scroll_with_delta(vec2(0.0, delta));
    ui.ctx().request_repaint();
}

/// 目前的方框（內容座標的 `y`）；放開滑鼠後結束框選。
pub fn current(ui: &Ui, tab: &mut Tab, top: f32) -> Option<Rect> {
    let marquee = tab.marquee.as_mut()?;
    let (down, pointer) = ui.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos()));
    if !down {
        tab.marquee = None;
        return None;
    }
    if let Some(pointer) = pointer {
        marquee.last = pointer;
    }
    Some(Rect::from_two_pos(
        marquee.start,
        pos2(marquee.last.x, marquee.last.y - top),
    ))
}
/// 選取框到的項目並畫出方框。`hits` 是 `entries` 的索引。
pub fn apply(ui: &Ui, tab: &mut Tab, frame: Rect, top: f32, area: Rect, hits: &[usize]) {
    let Some(marquee) = tab.marquee.as_ref() else {
        return;
    };
    let mut selected = marquee.base.clone();
    selected.extend(hits.iter().map(|&i| tab.entries[i].path.clone()));
    tab.selected = selected;
    if let Some(&last) = hits.last() {
        let path = tab.entries[last].path.clone();
        tab.anchor = Some(path.clone());
        tab.cursor = Some(path);
    }
    let accent = ui.visuals().hyperlink_color;
    let screen = frame.translate(egui::vec2(0.0, top));
    ui.painter().with_clip_rect(area).rect(
        screen,
        CornerRadius::same(2),
        accent.gamma_multiply(0.12),
        Stroke::new(1.0, accent),
        StrokeKind::Inside,
    );
}
