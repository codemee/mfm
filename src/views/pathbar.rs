//! 導覽按鈕與路徑列（麵包屑／文字輸入兩種模式）。

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, Layout, Sense, Ui, vec2};

use crate::dnd::Zone;
use crate::tab::Tab;
use crate::theme::{Icon, icon_button};

/// 輸入的文字轉成路徑：去掉引號，並把 `D:` 補成 `D:\`。
fn parse(text: &str) -> PathBuf {
    let text = text.trim().trim_matches('"');
    if cfg!(windows) && text.len() == 2 && text.ends_with(':') {
        return PathBuf::from(format!("{text}\\"));
    }
    PathBuf::from(text)
}

pub fn show(ui: &mut Ui, tab: &mut Tab, zones: &mut Vec<Zone>) {
    ui.horizontal(|ui| {
        if icon_button(ui, Icon::Back, !tab.back.is_empty(), "上一頁 (Alt+←)") {
            tab.go_back();
        }
        if icon_button(ui, Icon::Forward, !tab.forward.is_empty(), "下一頁 (Alt+→)") {
            tab.go_forward();
        }
        if icon_button(ui, Icon::Up, tab.path.parent().is_some(), "上一層 (Alt+↑)") {
            tab.go_up();
        }
        if icon_button(ui, Icon::Refresh, true, "重新整理 (F5)") {
            tab.reload(ui.ctx());
        }
        if tab.path_edit.is_some() {
            edit(ui, tab);
        } else {
            breadcrumbs(ui, tab, zones);
        }
    });
}

fn edit(ui: &mut Ui, tab: &mut Tab) {
    let Some(text) = tab.path_edit.as_mut() else {
        return;
    };
    let response = ui.add(egui::TextEdit::singleline(text).desired_width(f32::INFINITY));
    if tab.focus_path_edit {
        tab.focus_path_edit = false;
        response.request_focus();
    } else if response.lost_focus() {
        let submitted = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let path = parse(text);
        tab.path_edit = None;
        if submitted && !path.as_os_str().is_empty() {
            tab.navigate(path);
        }
    }
}

fn breadcrumbs(ui: &mut Ui, tab: &mut Tab, zones: &mut Vec<Zone>) {
    let mut parts: Vec<PathBuf> = tab.path.ancestors().map(Path::to_path_buf).collect();
    parts.reverse();
    let mut target = None;
    let width = ui.available_width();
    let (rect, background) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click());
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    // 路徑太長時捲到最右邊，目前資料夾永遠看得到
    egui::ScrollArea::horizontal()
        .id_salt(("crumbs", tab.id))
        .stick_to_right(true)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(&mut child, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.0;
                for (i, part) in parts.iter().enumerate() {
                    let name = part
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| part.display().to_string());
                    // 磁碟根目錄的祖先是 "C:\"，名稱去掉尾端分隔符號較清爽
                    let name = name.trim_end_matches('\\');
                    if i > 0 {
                        ui.weak("›");
                    }
                    let button = ui.button(name);
                    zones.push(Zone {
                        rect: button.rect.intersect(ui.clip_rect()),
                        folder: part.clone(),
                    });
                    if button.clicked() {
                        target = Some(part.clone());
                    }
                }
            });
        });
    if let Some(path) = target {
        tab.navigate(path);
    } else if background.clicked() {
        tab.path_edit = Some(tab.path.display().to_string());
        tab.focus_path_edit = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_typed_paths() {
        assert_eq!(parse("  \"C:\\a b\" "), PathBuf::from("C:\\a b"));
        if cfg!(windows) {
            assert_eq!(parse("D:"), PathBuf::from("D:\\"));
        }
    }
}
