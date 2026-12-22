pub mod details;
pub mod pathbar;

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

use crate::fs::{self, Entry};
use crate::platform;

/// 畫面上的操作結果，繪製結束後由 `App` 處理。
pub enum Action {
    Open(PathBuf),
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

/// 系統圖示的貼圖快取，以副檔名為鍵。
#[derive(Default)]
pub struct Icons {
    map: HashMap<(bool, String), Option<TextureHandle>>,
}

impl Icons {
    pub fn get(&mut self, ctx: &egui::Context, entry: &Entry) -> Option<TextureHandle> {
        self.map
            .entry((entry.is_dir, fs::extension(entry)))
            .or_insert_with(|| {
                let (w, h, pixels) = platform::file_icon(&entry.path, entry.is_dir)?;
                let image = ColorImage::from_rgba_unmultiplied([w, h], &pixels);
                Some(ctx.load_texture("file-icon", image, TextureOptions::LINEAR))
            })
            .clone()
    }
}
