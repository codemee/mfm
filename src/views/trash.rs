//! 資源回收筒頁籤裡的按鈕、滑鼠操作與右鍵功能表。
//!
//! 裡面的項目要先還原才能使用，因此沒有開啟、拖曳、改名等操作，也不用系統的右鍵功能表。

use std::path::PathBuf;

use eframe::egui::{self, Ui};

use super::Action;
use crate::fs::{Entry, Origin};
use crate::i18n::t;
use crate::platform::{self, Shortcut};
use crate::tab::Tab;

/// 對資源回收筒的操作；對象是按下當時選取的項目。
pub enum Command {
    /// 每一項是（在回收筒裡的位置, 要放回的位置）。
    Restore(Vec<(PathBuf, PathBuf)>),
    /// 每一項是（在回收筒裡的位置, 原本的名稱）。
    Purge(Vec<(PathBuf, String)>),
    Empty,
}

fn selected(tab: &Tab) -> impl Iterator<Item = &Entry> {
    let entries = tab.entries.iter();
    entries.filter(|e| tab.selected.contains(&e.path))
}

pub fn restore(tab: &Tab) -> Command {
    let items = selected(tab).map(|entry| {
        let from = origin(entry);
        let target = platform::restore_target(&entry.name, from.map(PathBuf::as_path));
        (entry.path.clone(), target)
    });
    Command::Restore(items.collect())
}

pub fn purge(tab: &Tab) -> Command {
    let items = selected(tab).map(|entry| (entry.path.clone(), entry.name.clone()));
    Command::Purge(items.collect())
}

fn origin(entry: &Entry) -> Option<&PathBuf> {
    let Origin(from) = entry.trashed.as_ref()?;
    from.as_ref()
}

/// 原本所在的資料夾。
pub fn location(entry: &Entry) -> String {
    match origin(entry) {
        Some(from) => from.parent().unwrap_or(from).display().to_string(),
        None => t("不明（還原時放到桌面）").to_owned(),
    }
}

fn empty_label() -> &'static str {
    if cfg!(windows) {
        t("清空資源回收筒")
    } else {
        t("清空垃圾桶")
    }
}

/// 清單上方的按鈕。
pub fn bar(ui: &mut Ui, tab: &Tab, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        let any = !tab.selected.is_empty();
        if ui
            .add_enabled(any, egui::Button::new(t("還原")))
            .on_hover_text(t("把選取的項目放回原本的位置"))
            .clicked()
        {
            actions.push(Action::Trash(restore(tab)));
        }
        if ui
            .add_enabled(any, egui::Button::new(t("永久刪除…")))
            .on_hover_text(platform::tip(t("永久刪除選取的項目"), Shortcut::Delete))
            .clicked()
        {
            actions.push(Action::Trash(purge(tab)));
        }
        let button = egui::Button::new(format!("{}…", empty_label()));
        if ui.add_enabled(!tab.entries.is_empty(), button).clicked() {
            actions.push(Action::Trash(Command::Empty));
        }
    });
}

/// 側邊欄與空白處右鍵功能表裡的「清空」。
pub fn empty_item(ui: &mut Ui, enabled: bool) -> Option<Action> {
    let button = egui::Button::new(format!("{}…", empty_label()));
    if !ui.add_enabled(enabled, button).clicked() {
        return None;
    }
    ui.close();
    Some(Action::Trash(Command::Empty))
}

/// 讀不到內容時的說明；需要系統權限時附上設定的位置。
pub fn error_help(ui: &mut Ui) {
    if let Some(url) = platform::trash_permission_url()
        && ui.button(t("開啟系統設定")).clicked()
    {
        platform::open_url(url);
    }
}

/// 規則和一般的清單相同：從圖示與名稱以外的地方拖曳時回傳 `true`，開始框選。
#[allow(clippy::too_many_arguments)]
pub fn item_input(
    response: &egui::Response,
    tab: &mut Tab,
    visible: &[usize],
    index: usize,
    modifiers: egui::Modifiers,
    selected: bool,
    on_handle: bool,
    actions: &mut Vec<Action>,
) -> bool {
    if response.drag_started_by(egui::PointerButton::Primary) {
        return !on_handle && !selected;
    }
    if response.clicked() {
        tab.click(visible, index, modifiers.command, modifiers.shift);
    } else if response.secondary_clicked() && !selected {
        tab.click(visible, index, false, false);
    }
    response.context_menu(|ui| {
        if ui.button(t("還原")).clicked() {
            actions.push(Action::Trash(restore(tab)));
            ui.close();
        }
        let button = egui::Button::new(t("永久刪除…"));
        let button = button.shortcut_text(platform::hint(Shortcut::Delete));
        if ui.add(button).clicked() {
            actions.push(Action::Trash(purge(tab)));
            ui.close();
        }
    });
    false
}

pub fn background_input(response: &egui::Response, tab: &mut Tab, actions: &mut Vec<Action>) {
    if response.clicked() || response.secondary_clicked() {
        tab.selected.clear();
    }
    let any = !tab.entries.is_empty();
    response.context_menu(|ui| actions.extend(empty_item(ui, any)));
}
