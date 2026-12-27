//! 導覽按鈕與路徑列（麵包屑／文字輸入兩種模式）。

use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, Layout, Sense, Ui, vec2};

use super::Action;
use crate::dnd::Zone;
use crate::fs::SortKey;
use crate::i18n::t;
use crate::platform::{self, Shortcut, hint, tip};
use crate::tab::{Tab, View, display_name};
use crate::theme::{Icon, icon_button, icon_response, icon_toggle};

/// 輸入的文字轉成路徑：去掉引號，並把 `D:` 補成 `D:\`。
fn parse(text: &str) -> PathBuf {
    let text = text.trim().trim_matches('"');
    if text == platform::trash_name() {
        return platform::trash_path().to_path_buf();
    }
    if cfg!(windows) && text.len() == 2 && text.ends_with(':') {
        return PathBuf::from(format!("{text}\\"));
    }
    PathBuf::from(text)
}

pub fn show(
    ui: &mut Ui,
    tab: &mut Tab,
    show_hidden: bool,
    zones: &mut Vec<Zone>,
    actions: &mut Vec<Action>,
) {
    ui.horizontal(|ui| {
        if icon_button(
            ui,
            Icon::Back,
            !tab.back.is_empty(),
            &tip(t("上一頁"), Shortcut::Back),
        ) {
            tab.go_back();
        }
        if icon_button(
            ui,
            Icon::Forward,
            !tab.forward.is_empty(),
            &tip(t("下一頁"), Shortcut::Forward),
        ) {
            tab.go_forward();
        }
        if icon_button(
            ui,
            Icon::Up,
            tab.path.parent().is_some() && !tab.is_trash(),
            &tip(t("上一層"), Shortcut::Up),
        ) {
            tab.go_up();
        }
        if icon_button(
            ui,
            Icon::Refresh,
            true,
            &tip(t("重新整理"), Shortcut::Refresh),
        ) {
            tab.reload(ui.ctx());
        }
        let filter_width = if tab.filter.is_some() {
            (ui.available_width() * 0.5).min(230.0)
        } else {
            24.0
        };
        let spacing = ui.spacing().item_spacing.x;
        let width = (ui.available_width() - filter_width - 24.0 - spacing * 2.0).max(0.0);
        if tab.path_edit.is_some() {
            edit(ui, tab, width);
        } else {
            breadcrumbs(ui, tab, width, zones);
        }
        view_menu(ui, tab, actions);
        filter(ui, tab, show_hidden);
    });
}

/// 檢視方式、排序與預覽窗格。
fn view_menu(ui: &mut Ui, tab: &mut Tab, actions: &mut Vec<Action>) {
    let button = icon_response(ui, Icon::View, true, t("檢視與排序"));
    egui::Popup::menu(&button).show(|ui| {
        let choice = |ui: &mut Ui, selected: bool, label: String, shortcut: String| {
            let button = egui::Button::selectable(selected, label).shortcut_text(shortcut);
            ui.add(button).clicked()
        };
        for (view, label, shortcut) in [
            (View::Details, "詳細清單", Shortcut::Details),
            (View::Grid, "中圖示", Shortcut::Grid),
            (View::Large, "大圖示", Shortcut::Large),
        ] {
            if choice(ui, tab.view == view, t(label).to_owned(), hint(shortcut)) {
                tab.view = view;
                tab.scroll_to_cursor = true;
                ui.close();
            }
        }
        ui.separator();
        for (key, label) in [
            (SortKey::Name, "依名稱"),
            (
                SortKey::Modified,
                if tab.is_trash() {
                    "依刪除日期"
                } else {
                    "依修改日期"
                },
            ),
            (SortKey::Kind, "依類型"),
            (SortKey::Size, "依大小"),
        ] {
            let arrow = match (tab.sort_key == key, tab.ascending) {
                (false, _) => "",
                (true, true) => " ↑",
                (true, false) => " ↓",
            };
            if choice(
                ui,
                tab.sort_key == key,
                format!("{}{arrow}", t(label)),
                String::new(),
            ) {
                tab.set_sort(key);
                ui.close();
            }
        }
        ui.separator();
        if ui
            .add(egui::Button::new(t("預覽窗格")).shortcut_text(hint(Shortcut::Preview)))
            .clicked()
        {
            actions.push(Action::TogglePreview);
            ui.close();
        }
        ui.menu_button(t("所有快捷鍵"), shortcut_list);
    });
}

fn shortcut_list(ui: &mut Ui) {
    egui::Grid::new("shortcuts")
        .num_columns(2)
        .spacing(vec2(24.0, 3.0))
        .show(ui, |ui| {
            use Shortcut::*;
            for (action, shortcuts) in [
                ("新增／關閉頁籤", &[NewTab, CloseTab][..]),
                ("放大／還原窗格", &[]),
                ("上一頁／下一頁", &[Back, Forward]),
                ("上一層", &[Up]),
                ("重新整理", &[Refresh]),
                ("輸入路徑", &[EditPath]),
                ("篩選", &[Filter]),
                ("搜尋子資料夾", &[Search]),
                ("開啟所在資料夾", &[Locate]),
                ("詳細清單／中圖示／大圖示", &[Details, Grid, Large]),
                ("側邊欄", &[Sidebar]),
                ("預覽窗格", &[Preview]),
                ("加到最愛", &[Favorite]),
                ("顯示隱藏項目", &[ShowHidden]),
                ("複製／剪下／貼上", &[Copy, Cut, Paste]),
                ("復原檔案操作", &[Undo]),
                ("刪除／永久刪除", &[Delete, DeletePermanently]),
                ("重新命名", &[Rename]),
                ("新增資料夾", &[NewFolder]),
                ("全選／取消選取", &[SelectAll]),
                ("跳到檔案", &[]),
            ] {
                ui.label(t(action));
                let mut keys: Vec<String> = shortcuts.iter().map(|&s| hint(s)).collect();
                match shortcuts {
                    [] if action == "跳到檔案" => keys.push(t("直接打名稱開頭").to_owned()),
                    [] => keys.push(t("雙擊頁籤").to_owned()),
                    [SelectAll] => keys.push("Esc".to_owned()),
                    _ => {}
                }
                ui.weak(keys.join("／"));
                ui.end_row();
            }
        });
}
/// 即時篩選：未開啟時是放大鏡按鈕。
fn filter(ui: &mut Ui, tab: &mut Tab, show_hidden: bool) {
    let Some(text) = tab.filter.as_mut() else {
        if icon_button(ui, Icon::Search, true, &tip(t("篩選"), Shortcut::Filter)) {
            tab.open_filter(false);
        }
        return;
    };
    let buttons = 2.0 * (24.0 + ui.spacing().item_spacing.x);
    let hint = if tab.deep {
        t("搜尋子資料夾…")
    } else {
        t("篩選…")
    };
    let response = ui.add(
        egui::TextEdit::singleline(text)
            .id_salt(("filter", tab.id))
            .hint_text(hint)
            .desired_width((ui.available_width() - buttons - 8.0).max(0.0)),
    );
    let empty = text.trim().is_empty();
    if tab.focus_filter {
        tab.focus_filter = false;
        response.request_focus();
    }
    if response.changed() {
        tab.prune_selection(show_hidden);
    }
    let subfolders = icon_toggle(
        ui,
        Icon::Subfolders,
        tab.deep,
        &tip(t("包含子資料夾"), Shortcut::Search),
    );
    if subfolders.clicked() {
        tab.open_filter(!tab.deep);
    } else if response.has_focus() {
        // 輸入中也能切換範圍；其他平台比對時不管多按的 Shift，先查有 Shift 的
        if platform::pressed(ui.ctx(), Shortcut::Search) {
            tab.deep = true;
        } else if platform::pressed(ui.ctx(), Shortcut::Filter) {
            tab.deep = false;
        }
    }
    let mut close = icon_button(ui, Icon::Close, true, t("取消篩選 (Esc)"));
    if response.lost_focus() {
        let (enter, escape) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Enter),
                i.key_pressed(egui::Key::Escape),
            )
        });
        // Enter 選取第一個符合的項目，接著可用方向鍵移動
        if enter && let Some(&first) = tab.visible(show_hidden).first() {
            tab.select_only(tab.entries[first].path.clone());
        }
        close |= escape || (empty && !enter && !subfolders.contains_pointer());
    }
    if close {
        tab.filter = None;
        tab.scroll_to_cursor = true;
    }
}

fn edit(ui: &mut Ui, tab: &mut Tab, width: f32) {
    let Some(text) = tab.path_edit.as_mut() else {
        return;
    };
    let response = ui.add(egui::TextEdit::singleline(text).desired_width((width - 8.0).max(0.0)));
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

fn breadcrumbs(ui: &mut Ui, tab: &mut Tab, width: f32, zones: &mut Vec<Zone>) {
    let mut parts: Vec<PathBuf> = if tab.is_trash() {
        vec![tab.path.clone()]
    } else {
        tab.path.ancestors().map(Path::to_path_buf).collect()
    };
    parts.reverse();
    let mut target = None;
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
                    let name = display_name(part);
                    // 磁碟根目錄的祖先是 "C:\"，名稱去掉尾端分隔符號較清爽
                    let name = name.trim_end_matches('\\');
                    if i > 0 {
                        ui.weak("›");
                    }
                    let button = ui.button(name);
                    zones.push(Zone::folder(
                        button.rect.intersect(ui.clip_rect()),
                        part.clone(),
                    ));
                    if button.clicked() {
                        target = Some(part.clone());
                    }
                }
            });
        });
    if let Some(path) = target {
        tab.navigate(path);
    } else if background.clicked() {
        tab.edit_path();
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
        assert!(platform::is_trash(&parse(platform::trash_name())));
    }
}
