//! 詳細清單檢視（虛擬化，只繪製看得到的列）。

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::SystemTime;

use chrono::{DateTime, Local};
use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::{self, Align, Layout, Sense, Ui, vec2};
use egui_extras::{Column, TableBuilder};

use super::{Action, Icons};
use crate::dnd::Zone;
use crate::fs::{self, Entry, SortKey};
use crate::tab::Tab;

const ROW_HEIGHT: f32 = 24.0;

fn format_time(time: Option<SystemTime>) -> String {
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

fn kind(entry: &Entry) -> String {
    let ext = fs::extension(entry);
    match (entry.is_dir, ext.is_empty()) {
        (true, _) => "資料夾".into(),
        (false, true) => "檔案".into(),
        (false, false) => format!("{} 檔案", ext.to_uppercase()),
    }
}

/// 清單內的檔名輸入框。`Enter` 或點別處確定，`Esc` 取消。
fn rename_editor(ui: &mut Ui, tab: &mut Tab, entry: &Entry, actions: &mut Vec<Action>) {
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

pub fn show(
    ui: &mut Ui,
    tab: &mut Tab,
    show_hidden: bool,
    cut: &HashSet<PathBuf>,
    icons: &mut Icons,
    actions: &mut Vec<Action>,
    zones: &mut Vec<Zone>,
) {
    let visible = tab.visible(show_hidden);
    let modifiers = ui.input(|i| i.modifiers);

    // 先註冊整塊背景：之後加入的列會蓋在上面，只有空白處的點擊落到背景
    let area = ui.available_rect_before_wrap();
    let background = ui.interact(
        area,
        ui.scope_id().with(("background", tab.id)),
        Sense::click(),
    );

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
        .column(Column::remainder().at_least(160.0).clip(true))
        .column(
            Column::initial(130.0)
                .at_least(60.0)
                .resizable(true)
                .clip(true),
        )
        .column(
            Column::initial(90.0)
                .at_least(50.0)
                .resizable(true)
                .clip(true),
        )
        .column(
            Column::initial(80.0)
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

    table
        .header(ROW_HEIGHT, |mut header| {
            for (title, key) in [
                ("名稱", SortKey::Name),
                ("修改日期", SortKey::Modified),
                ("類型", SortKey::Kind),
                ("大小", SortKey::Size),
            ] {
                header.col(|ui| {
                    let arrow = match (tab.sort_key == key, tab.ascending) {
                        (false, _) => "",
                        (true, true) => " ↑",
                        (true, false) => " ↓",
                    };
                    let label = egui::RichText::new(format!("{title}{arrow}")).weak();
                    if ui.add(egui::Button::new(label)).clicked() {
                        clicked_header = Some(key);
                    }
                });
            }
        })
        .body(|body| {
            body.rows(ROW_HEIGHT, visible.len(), |mut row| {
                let index = visible[row.index()];
                let entry = tab.entries[index].clone();
                let selected = tab.selected.contains(&entry.path);
                row.set_selected(selected);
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
                        ui.add(egui::Label::new(if faded { text.weak() } else { text }).truncate());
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
                    zones.push(Zone {
                        rect: response.rect.intersect(clip),
                        folder: entry.path.clone(),
                    });
                }
                if response.drag_started_by(egui::PointerButton::Primary) {
                    if !selected {
                        tab.click(&visible, index, false, false);
                    }
                    actions.push(Action::StartDrag(tab.id));
                } else if response.double_clicked() {
                    actions.push(if entry.is_dir && modifiers.command {
                        Action::OpenInNewTab(entry.path.clone())
                    } else {
                        Action::Open(entry.path.clone())
                    });
                } else if response.clicked() {
                    tab.click(&visible, index, modifiers.command, modifiers.shift);
                } else if response.middle_clicked() && entry.is_dir {
                    actions.push(Action::OpenInNewTab(entry.path.clone()));
                } else if response.secondary_clicked() {
                    // 右鍵點在未選取的項目上時，改為只選它
                    if !selected {
                        tab.click(&visible, index, false, false);
                    }
                    actions.push(Action::Menu {
                        tab: tab.id,
                        background: false,
                    });
                }
            });
        });

    if let Some(key) = clicked_header {
        tab.set_sort(key);
    }
    if background.clicked() {
        tab.selected.clear();
    } else if background.secondary_clicked() {
        tab.selected.clear();
        actions.push(Action::Menu {
            tab: tab.id,
            background: true,
        });
    }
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
