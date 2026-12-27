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

use super::{Action, Icons, background_input, item_input, marquee, trash};
use crate::dnd::Zone;
use crate::fs::{self, Entry, SortKey};
use crate::i18n::{fill, t};
use crate::platform::{Shortcut, Space, tip};
use crate::tab::Tab;

const ROW_HEIGHT: f32 = 24.0;
/// 名稱欄自動填滿窗格時的最小寬度。
const NAME_WIDTH: f32 = 160.0;
/// 拖曳分隔線時各欄的最小寬度。
const MIN_WIDTHS: [f32; COUNT] = [80.0, 60.0, 50.0, 50.0, 60.0];
/// 欄位的標題與排序方式；[`LOCATION`] 不能用來排序。
const HEADERS: [(&str, Option<SortKey>); COUNT] = [
    ("名稱", Some(SortKey::Name)),
    ("修改日期", Some(SortKey::Modified)),
    ("類型", Some(SortKey::Kind)),
    ("大小", Some(SortKey::Size)),
    ("位置", None),
];
const COUNT: usize = 5;
/// 搜尋結果所在的資料夾。
const LOCATION: usize = 4;

/// 欄位的標題；資源回收筒列出的是刪除的時間與原本的位置。
fn title(tab: &Tab, column: usize) -> &'static str {
    match column {
        1 if tab.is_trash() => t("刪除日期"),
        LOCATION if tab.is_trash() => t("原始位置"),
        _ => t(HEADERS[column].0),
    }
}

/// 由左到右顯示的欄位；只有搜尋結果與資源回收筒需要列出位置。
fn shown(tab: &Tab) -> &'static [usize] {
    if tab.is_search() || tab.is_trash() {
        &[0, LOCATION, 1, 2, 3]
    } else {
        &[0, 1, 2, 3]
    }
}

/// 各欄寬度。`egui_extras` 內建的拖曳每一幀都拿分隔線目前的位置修正欄寬，名稱欄
/// 又會自動補滿剩餘空間，分隔線因此留在原地、欄寬一路縮到底，所以改由這裡處理。
#[derive(Clone, Copy)]
struct Columns {
    widths: [f32; COUNT],
    /// 調整過任何一欄後，名稱欄就不再隨窗格寬度伸縮。
    adjusted: bool,
    /// 拖曳中的分隔線。
    drag: Option<Drag>,
}

#[derive(Clone, Copy)]
struct Drag {
    /// 開始拖曳時該欄的寬度；一律從這裡加上滑鼠的總位移，誤差不會累積。
    width: f32,
    /// 開始拖曳時整張表的寬度。拖曳中不縮小，捲動位置才不會跟著跑掉。
    table: f32,
}

impl Default for Columns {
    fn default() -> Self {
        Self {
            widths: [NAME_WIDTH, 130.0, 90.0, 80.0, 180.0],
            adjusted: false,
            drag: None,
        }
    }
}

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

/// 磁碟的剩餘空間與總容量。
pub fn format_space(space: Space) -> String {
    fill(
        "剩餘 {free}，共 {total}",
        &[
            ("free", format_size(space.free)),
            ("total", format_size(space.total)),
        ],
    )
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
    let columns_id = egui::Id::unique(("details-columns", tab.id));
    let mut columns: Columns = ui.data(|d| d.get_temp(columns_id)).unwrap_or_default();
    // 欄寬以外的部分：儲存格左右的留白與垂直捲軸
    let shown = shown(tab);
    let extra = ui.visuals().table.cell_margin.sum().x * shown.len() as f32
        + ui.spacing().scroll.allocated_width();
    if !columns.adjusted {
        let others: f32 = shown[1..].iter().map(|&i| columns.widths[i]).sum();
        columns.widths[0] = (ui.available_width() - extra - others).max(NAME_WIDTH);
    }
    let needed = shown.iter().map(|&i| columns.widths[i]).sum::<f32>() + extra;
    let needed = columns.drag.map_or(needed, |d| needed.max(d.table));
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
            table(
                ui,
                tab,
                &mut columns,
                show_hidden,
                cut,
                icons,
                actions,
                zones,
            );
        });
    ui.spacing_mut().scroll = previous_style;
    ui.data_mut(|d| d.insert_temp(columns_id, columns));
}

/// 畫出各欄右側的分隔線並處理拖曳；雙擊時配合內容調整寬度。`area` 是整張表的範圍。
fn dividers(ui: &mut Ui, tab: &Tab, visible: &[usize], columns: &mut Columns, area: egui::Rect) {
    let y = area.y_range();
    // 儲存格 `Response` 的位置慢一幀，直接從欄寬推算，線才會和內容對齊
    let margin = ui.visuals().table.cell_margin.sum().x;
    let mut x = area.left();
    let shown = shown(tab);
    let rights: Vec<f32> = shown
        .iter()
        .map(|&i| {
            x += columns.widths[i] + margin;
            x
        })
        .collect();
    let table = ui.min_rect().width();
    let mut dragging = None;
    for (place, (&i, &x)) in shown.iter().zip(&rights).enumerate() {
        let grab = ui.style().interaction.resize_grab_radius_side;
        // 最後一條的右邊是捲軸，不要蓋到
        let after = if place + 1 == rights.len() { 0.0 } else { grab };
        let response = ui
            .interact(
                egui::Rect::from_x_y_ranges(x - grab..=x + after, y),
                egui::Id::unique(("details-divider", tab.id, i)),
                Sense::click_and_drag(),
            )
            .on_hover_and_drag_cursor(egui::CursorIcon::ResizeColumn);
        if response.double_clicked() {
            columns.widths[i] = content_width(ui, tab, visible, i).max(MIN_WIDTHS[i]);
            columns.adjusted = true;
            ui.ctx().request_repaint();
        } else if let Some(delta) = response.total_drag_delta() {
            let drag = columns.drag.unwrap_or(Drag {
                width: columns.widths[i],
                table,
            });
            columns.widths[i] = (drag.width + delta.x).max(MIN_WIDTHS[i]);
            columns.adjusted = true;
            dragging = Some(drag);
            ui.ctx().request_repaint();
        }
        let state = egui::HighlightState::new(
            response.hovered(),
            response.is_pointer_button_down_on() || response.dragged(),
        );
        // 平常只淡淡提示位置，滑鼠移上去才明顯
        let mut idle = ui.visuals().table_resize_stroke();
        idle.color = idle.color.gamma_multiply(0.35);
        let stroke = ui.resize_line_stroke(response.id, state, idle);
        ui.painter().vline(x, y, stroke);
    }
    columns.drag = dragging;
}

fn location(tab: &Tab, entry: &Entry) -> String {
    if entry.trashed.is_some() {
        return trash::location(entry);
    }
    let location = tab.location(entry);
    if location.is_empty() {
        t("目前資料夾").to_owned()
    } else {
        location
    }
}

/// 第 `column` 欄完整顯示表頭與所有項目需要的寬度。
fn content_width(ui: &Ui, tab: &Tab, visible: &[usize], column: usize) -> f32 {
    let measure = |text: String, style: egui::TextStyle| {
        let font = style.resolve(ui.style());
        ui.painter()
            .layout_no_wrap(text, font, egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    // 預留排序箭頭的位置，排序方式改變時表頭也放得下
    let header = measure(format!("{} ↓", title(tab, column)), egui::TextStyle::Button)
        + 2.0 * ui.spacing().button_padding.x;
    let cells = visible.iter().map(|&index| {
        let entry = &tab.entries[index];
        let (text, padding) = match column {
            0 => (entry.name.clone(), 16.0 + ui.spacing().item_spacing.x),
            LOCATION => (location(tab, entry), 0.0),
            1 => (format_time(entry.modified), 0.0),
            2 => (kind(entry), 0.0),
            _ if entry.is_dir => (String::new(), 0.0),
            _ => (format_size(entry.size), 6.0),
        };
        measure(text, egui::TextStyle::Body) + padding
    });
    // 多留一點，避免四捨五入後剛好放不下
    cells.fold(header, f32::max).ceil() + 1.0
}

#[allow(clippy::too_many_arguments)]
fn table(
    ui: &mut Ui,
    tab: &mut Tab,
    columns: &mut Columns,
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
        .cell_layout(Layout::left_to_right(Align::Center));
    let shown = shown(tab);
    for &i in shown {
        table = table.column(Column::exact(columns.widths[i]));
    }
    if let Some(row) = cursor_row {
        table = table.scroll_to_row(row, None);
    }
    if cursor_row.is_some() || !tab.is_loading() {
        tab.scroll_to_cursor = false;
    }

    table
        .header(ROW_HEIGHT, |mut header| {
            for (title, key) in shown.iter().map(|&i| (title(tab, i), HEADERS[i].1)) {
                header.col(|ui| {
                    let Some(key) = key else {
                        // 和其他標題的按鈕對齊
                        ui.add_space(ui.spacing().button_padding.x);
                        ui.weak(title);
                        return;
                    };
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
                if shown.contains(&LOCATION) {
                    row.col(|ui| {
                        let text = egui::RichText::new(location(tab, &entry)).weak();
                        if tab.is_trash() {
                            ui.add(egui::Label::new(text).truncate());
                            return;
                        }
                        let label = egui::Label::new(text)
                            .truncate()
                            .show_tooltip_when_elided(false)
                            .sense(Sense::click());
                        let folder = entry.path.parent().unwrap_or(&entry.path);
                        let hint = tip(t("開啟所在資料夾"), Shortcut::Locate);
                        let response = ui
                            .add(label)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(format!("{hint}\n{}", folder.display()));
                        if response.clicked() {
                            actions.push(Action::Locate(entry.path.clone()));
                        }
                    });
                }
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
                if entry.is_dir && !tab.is_trash() {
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

    dividers(ui, tab, &visible, columns, area);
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
