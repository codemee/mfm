pub mod details;
pub mod grid;
pub mod pathbar;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

use crate::fs::{self, Entry};
use crate::platform;
use crate::tab::Tab;

/// 畫面上的操作結果，繪製結束後由 `App` 處理。
pub enum Action {
    Open(PathBuf),
    /// 作用中頁籤切換到這個資料夾。
    Navigate(PathBuf),
    AddFavorite(PathBuf),
    TogglePreview,
    OpenInNewTab(PathBuf),
    /// 開始拖曳該頁籤選取的項目。
    StartDrag(u64),
    Rename {
        tab: u64,
        path: PathBuf,
        name: String,
    },
    Menu {
        tab: u64,
        /// `true` 為資料夾空白處，`false` 為目前選取的項目。
        background: bool,
    },
}

/// 清單列與圖示格共用的滑鼠操作。
pub fn item_input(
    response: &egui::Response,
    tab: &mut Tab,
    visible: &[usize],
    index: usize,
    modifiers: egui::Modifiers,
    selected: bool,
    actions: &mut Vec<Action>,
) {
    let entry = &tab.entries[index];
    let (path, is_dir) = (entry.path.clone(), entry.is_dir);
    if response.drag_started_by(egui::PointerButton::Primary) {
        if !selected {
            tab.click(visible, index, false, false);
        }
        actions.push(Action::StartDrag(tab.id));
    } else if response.double_clicked() {
        actions.push(if is_dir && modifiers.command {
            Action::OpenInNewTab(path)
        } else {
            Action::Open(path)
        });
    } else if response.clicked() {
        tab.click(visible, index, modifiers.command, modifiers.shift);
    } else if response.middle_clicked() && is_dir {
        actions.push(Action::OpenInNewTab(path));
    } else if response.secondary_clicked() {
        // 右鍵點在未選取的項目上時，改為只選它
        if !selected {
            tab.click(visible, index, false, false);
        }
        actions.push(Action::Menu {
            tab: tab.id,
            background: false,
        });
    }
}

/// 點在資料夾空白處。
pub fn background_input(response: &egui::Response, tab: &mut Tab, actions: &mut Vec<Action>) {
    if response.clicked() {
        tab.selected.clear();
    } else if response.secondary_clicked() {
        tab.selected.clear();
        actions.push(Action::Menu {
            tab: tab.id,
            background: true,
        });
    }
}

/// 把 RGBA 像素上傳成貼圖。
pub fn texture(
    ctx: &egui::Context,
    (w, h, pixels): (usize, usize, Vec<u8>),
) -> Option<TextureHandle> {
    let image = ColorImage::from_rgba_unmultiplied([w, h], &pixels);
    Some(ctx.load_texture("file-icon", image, TextureOptions::LINEAR))
}

/// 系統圖示的貼圖快取，以副檔名為鍵。
#[derive(Default)]
pub struct Icons {
    map: HashMap<(bool, String), Option<TextureHandle>>,
}

impl Icons {
    /// 一般資料夾圖示。
    pub fn folder(&mut self, ctx: &egui::Context) -> Option<TextureHandle> {
        self.map
            .entry((true, String::new()))
            .or_insert_with(|| texture(ctx, platform::file_icon(Path::new("folder"), true)?))
            .clone()
    }

    pub fn get(&mut self, ctx: &egui::Context, entry: &Entry) -> Option<TextureHandle> {
        self.map
            .entry((entry.is_dir, fs::extension(entry)))
            .or_insert_with(|| texture(ctx, platform::file_icon(&entry.path, entry.is_dir)?))
            .clone()
    }
}
