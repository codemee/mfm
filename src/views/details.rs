//! 詳細清單檢視（虛擬化，只繪製看得到的列）。

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::SystemTime;

use chrono::{DateTime, Local};
use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::{
    self, Align, Layout, Sense, Ui,
    scroll_area::{DragScroll, ScrollSource},
    vec2,
};
use egui_extras::{Column, TableBuilder};

use super::{Action, Icons, background_input, item_input, marquee};
use crate::dnd::Zone;
use crate::fs::{self, Entry, SortKey};
use crate::i18n::{fill, t};
use crate::tab::Tab;

const ROW_HEIGHT: f32 = 24.0;
/// 名稱欄的最小寬度。
const NAME_WIDTH: f32 = 160.0;
/// 修改日期、類型、大小三欄的初始寬度。
const COLUMN_WIDTHS: [f32; 3] = [130.0, 90.0, 80.0];

pub fn format_time(time: Option<SystemTime>) -> String {
    time.map(|t| {
        DateTime::<Local>::from(t)
            .format("%Y/%m/%d %H:%M")
            .to_string()
    })
    .unwrap_or_default()
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

pub fn kind(entry: &Entry) -> String {
    let ext = fs::extension(entry);
    match (entry.is_dir, ext.is_empty()) {
        (true, _) => t("資料夾").into(),
        (false, true) => t("檔案").into(),
        (false, false) => fill("{extension} 檔案", &[("extension", ext.to_uppercase())]),
    }
}

/// 清單內的檔名輸入框。`Enter` 或點別處確定，`Esc` 取消。
pub(super) fn rename_editor(ui: &mut Ui, tab: &mut Tab, entry: &Entry, actions: &mut Vec<Action>) {
    let id = tab.id;
    let Some(rename) = tab.renaming.as_mut() else {
        return;
    };
    let mut output = egui::TextEdit::singleline(&mut rename.text)
        .desired_width(f32::INFINITY)
        .show(ui);
    if rename.focus {
        rename.focus = false;
        output.response.request_focus();
        // 檔案只選主檔名，改名時不會誤刪副檔名
        let stem = match rename.text.rfind('.') {
            Some(dot) if dot > 0 && !entry.is_dir => rename.text[..dot].chars().count(),
            _ => rename.text.chars().count(),
        };
        output
            .state
            .cursor
            .set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(stem))));
        output.state.store(ui.ctx(), output.response.id);
    } else if output.response.lost_focus() {
        let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
        let name = rename.text.trim().to_owned();
        if !cancelled && !name.is_empty() && name != entry.name {
            actions.push(Action::Rename {
                tab: id,
                path: entry.path.clone(),
                name,
            });
        }
        tab.renaming = None;
    }
}

/// 窗格放不下所有欄位時可以左右捲動。
pub fn show(
    ui: &mut Ui,
    tab: &mut Tab,
    show_hidden: bool,
    cut: &HashSet<PathBuf>,
    icons: &mut Icons,
    actions: &mut Vec<Action>,
    zones: &mut Vec<Zone>,
) {
    // 欄寬可以拖曳調整，用上一幀量到的值算出整張表需要多寬
    let widths_id = egui::Id::unique(("details-columns", tab.id));
    let fixed: f32 = ui
        .data(|d| d.get_temp(widths_id))
        .unwrap_or_else(|| COLUMN_WIDTHS.iter().sum());
    let needed = NAME_WIDTH
        + fixed
        + 3.0 * ui.spacing().item_spacing.x
        + ui.spacing().scroll.allocated_width();
    // 兩個方向用同一種細捲軸；滑鼠沒移上去時也淡淡顯示，才知道還有內容可以捲
    let previous_style = ui.spacing().scroll;
    ui.spacing_mut().scroll.dormant_handle_opacity = 0.4;
    egui::ScrollArea::horizontal()
        .id_salt(("details", tab.id))
        .auto_shrink(false)
        // 預設最少 64 點高，矮窗格會把狀態列擠出畫面
        .min_scrolled_height(0.0)
        // 拖曳是用來搬檔案和框選，不捲動
        .scroll_source(ScrollSource {
            drag: DragScroll::Never,
            ..ScrollSource::ALL
        })
        .show(ui, |ui| {
            ui.set_width(needed.max(ui.available_width()));
            let measured = table(ui, tab, show_hidden, cut, icons, actions, zones);
            ui.data_mut(|d| d.insert_temp(widths_id, measured));
        });
    ui.spacing_mut().scroll = previous_style;
}

/// 回傳名稱以外三欄目前的總寬度。
fn table(
    ui: &mut Ui,
    tab: &mut Tab,
    show_hidden: bool,
    cut: &HashSet<PathBuf>,
    icons: &mut Icons,
    actions: &mut Vec<Action>,
    zones: &mut Vec<Zone>,
) -> f32 {
    let visible = tab.visible(show_hidden);
    let modifiers = ui.input(|i| i.modifiers);

    // 先註冊整塊背景：之後加入的列會蓋在上面，只有空白處的點擊落到背景
    let area = ui.available_rect_before_wrap();
    let background = ui.interact(
        area,
        ui.scope_id().with(("background", tab.id)),
        Sense::click_and_drag(),
    );
    let press = ui.input(|i| i.pointer.press_origin());
    let pitch = ROW_HEIGHT + ui.spacing().item_spacing.y;
    // 第一列頂端的螢幕高度，隨捲動改變
    let mut top = None;
    let mut start_marquee = background.drag_started_by(egui::PointerButton::Primary);

    let cursor_row = tab
        .scroll_to_cursor
        .then(|| {
            let cursor = tab.cursor.as_ref()?;
            visible.iter().position(|&i| &tab.entries[i].path == cursor)
        })
        .flatten();

    let mut clicked_header = None;
    // 捲出畫面的列不能當放置目標（扣掉表頭）
    let mut clip = area.intersect(ui.clip_rect());
    clip.min.y += ROW_HEIGHT;
    let mut table = TableBuilder::new(ui)
        .id_salt(("files", tab.id))
        .sense(Sense::click_and_drag())
        .drag_to_scroll(egui::scroll_area::DragScroll::Never)
        .auto_shrink(false)
        // 預設最少 200 點高，矮窗格會把狀態列擠出畫面
        .min_scrolled_height(0.0)
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::remainder().at_least(NAME_WIDTH).clip(true))
        .column(
            Column::initial(COLUMN_WIDTHS[0])
                .at_least(60.0)
                .resizable(true)
                .clip(true),
        )
        .column(
            Column::initial(COLUMN_WIDTHS[1])
                .at_least(50.0)
                .resizable(true)
                .clip(true),
        )
        .column(
            Column::initial(COLUMN_WIDTHS[2])
                .at_least(50.0)
                .resizable(true)
                .clip(true),
        );
    if let Some(row) = cursor_row {
        table = table.scroll_to_row(row, None);
    }
    if cursor_row.is_some() || !tab.is_loading() {
        tab.scroll_to_cursor = false;
    }

    let mut fixed = 0.0;
    table
        .header(ROW_HEIGHT, |mut header| {
            for (title, key) in [
                ("名稱", SortKey::Name),
                ("修改日期", SortKey::Modified),
                ("類型", SortKey::Kind),
                ("大小", SortKey::Size),
            ] {
                let (rect, _) = header.col(|ui| {
                    let arrow = match (tab.sort_key == key, tab.ascending) {
                        (false, _) => "",
                        (true, true) => " ↑",
                        (true, false) => " ↓",
                    };
                    let label = egui::RichText::new(format!("{}{arrow}", t(title))).weak();
                    if ui.add(egui::Button::new(label)).clicked() {
                        clicked_header = Some(key);
                    }
                });
                if key != SortKey::Name {
                    fixed += rect.width();
                }
            }
        })
        .body(|mut body| {
            marquee::auto_scroll(body.ui_mut(), tab, clip);
            body.rows(ROW_HEIGHT, visible.len(), |mut row| {
                let index = visible[row.index()];
                let entry = tab.entries[index].clone();
                let selected = tab.selected.contains(&entry.path);
                row.set_selected(selected);
                let row_index = row.index();
                // 這個水平位置以左是圖示與名稱，從這裡拖曳代表搬檔案
                let mut handle = 0.0;
                row.col(|ui| {
                    // 剪下中的項目和隱藏項目一樣淡化
                    let faded = entry.hidden || cut.contains(&entry.path);
                    if let Some(icon) = icons.get(ui.ctx(), &entry) {
                        let tint = if faded { 0.45 } else { 1.0 };
                        ui.add(
                            egui::Image::new((icon.id(), vec2(16.0, 16.0)))
                                .tint(egui::Color32::WHITE.gamma_multiply(tint)),
                        );
                    }
                    if tab.renaming.as_ref().is_some_and(|r| r.path == entry.path) {
                        rename_editor(ui, tab, &entry, actions);
                    } else {
                        let text = egui::RichText::new(&entry.name);
                        let text = if faded { text.weak() } else { text };
                        let label = ui.add(egui::Label::new(text).truncate());
                        handle = label.rect.max.x + 8.0;
                    }
                });
                row.col(|ui| {
                    ui.weak(format_time(entry.modified));
                });
                row.col(|ui| {
                    ui.weak(kind(&entry));
                });
                row.col(|ui| {
                    if !entry.is_dir {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(6.0);
                            ui.weak(format_size(entry.size));
                        });
                    }
                });

                let response = row.response();
                if entry.is_dir {
                    // 資料夾列本身是放置目標
                    zones.push(Zone::folder(
                        response.rect.intersect(clip),
                        entry.path.clone(),
                    ));
                }
                top.get_or_insert(response.rect.min.y - row_index as f32 * pitch);
                let on_handle = press.is_some_and(|p| p.x <= handle);
                start_marquee |= item_input(
                    &response, tab, &visible, index, modifiers, selected, on_handle, actions,
                );
            });
        });

    if let Some(key) = clicked_header {
        tab.set_sort(key);
    }
    background_input(&background, tab, actions);
    let top = top.unwrap_or(area.top() + ROW_HEIGHT);
    if start_marquee {
        marquee::begin(ui, tab, top);
    }
    if let Some(frame) = marquee::current(ui, tab, top) {
        // 整列都算，只看垂直範圍
        let rows = visible.len() as f32;
        let first = (frame.top() / pitch).floor().clamp(0.0, rows) as usize;
        let end = (frame.bottom() / pitch).ceil().clamp(0.0, rows) as usize;
        marquee::apply(ui, tab, frame, top, clip, &visible[first..end.max(first)]);
    }
    fixed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.0 MB");
    }
}
