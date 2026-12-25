//! 版面與視窗大小的保存與還原。
//!
//! 用 RON 而不是 JSON：`DockState` 裡尚未繪製的節點矩形含有無限大，JSON 無法往返。

use std::path::PathBuf;

use egui_dock::DockState;
use serde::{Deserialize, Serialize};

use crate::settings::Prefs;
use crate::tab::Tab;

#[derive(Serialize, Deserialize)]
pub struct Config {
    pub window_size: [f32; 2],
    pub show_hidden: bool,
    #[serde(default = "yes")]
    pub show_sidebar: bool,
    #[serde(default = "sidebar_width")]
    pub sidebar_width: f32,
    /// `None` 表示尚未自訂，使用系統的常用資料夾。
    #[serde(default)]
    pub favorites: Option<Vec<PathBuf>>,
    /// 側邊欄的「快速存取」與「最愛」是否展開。
    #[serde(default = "yes")]
    pub quick_open: bool,
    #[serde(default = "yes")]
    pub favorites_open: bool,
    pub dock: Option<DockState<Tab>>,
    #[serde(default)]
    pub show_preview: bool,
    #[serde(default = "preview_width")]
    pub preview_width: f32,
    /// 預覽窗格的配色與底色。
    #[serde(default)]
    pub preview_colors: String,
    #[serde(default)]
    pub prefs: Prefs,
}

fn yes() -> bool {
    true
}

fn sidebar_width() -> f32 {
    200.0
}

fn preview_width() -> f32 {
    280.0
}

impl Default for Config {
    fn default() -> Self {
        Self {
            window_size: [1100.0, 700.0],
            show_hidden: false,
            show_sidebar: yes(),
            sidebar_width: sidebar_width(),
            favorites: None,
            quick_open: yes(),
            favorites_open: yes(),
            dock: None,
            show_preview: false,
            preview_width: preview_width(),
            preview_colors: String::new(),
            prefs: Prefs::default(),
        }
    }
}

/// mfm 的設定資料夾。
pub fn dir() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "mfm")?;
    Some(dirs.config_dir().to_path_buf())
}

fn file_path() -> Option<PathBuf> {
    Some(dir()?.join("layout.ron"))
}

impl Config {
    pub fn load() -> Self {
        file_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| ron::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// 序列化後的內容；呼叫端用來判斷是否真的有變動。
    pub fn serialize(&self) -> Option<String> {
        ron::to_string(self).ok()
    }

    /// 先寫暫存檔再改名，避免寫到一半中斷時毀掉原本的設定。
    pub fn write(text: &str) {
        let Some(path) = file_path() else { return };
        let Some(dir) = path.parent() else { return };
        let tmp = path.with_extension("tmp");
        if std::fs::create_dir_all(dir).is_ok() && std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::TabColor;

    #[test]
    fn reads_settings_without_sidebar_fields() {
        let old = "(window_size: (800.0, 600.0), show_hidden: true, dock: None)";
        let config: Config = ron::from_str(old).unwrap();
        assert!(config.show_sidebar && config.show_hidden);
        assert!(config.favorites.is_none());
        assert!(config.quick_open && config.favorites_open);
    }

    #[test]
    fn tab_color_round_trip() {
        // 舊版的頁籤沒有標色欄位
        let old = r#"(path: "a", sort_key: Name, ascending: true)"#;
        let mut tab: Tab = ron::from_str(old).unwrap();
        assert_eq!(tab.color, None);
        tab.color = Some(TabColor::Green);
        let back: Tab = ron::from_str(&ron::to_string(&tab).unwrap()).unwrap();
        assert_eq!(back.color, Some(TabColor::Green));
    }

    #[test]
    fn layout_round_trip() {
        let mut dock = DockState::new(vec![Tab::new(PathBuf::from(r"C:\a"))]);
        dock.main_surface_mut().split_right(
            egui_dock::NodeIndex::root(),
            0.5,
            vec![Tab::new(PathBuf::from(r"C:\中文"))],
        );
        let config = Config {
            dock: Some(dock),
            ..Default::default()
        };
        let text = config.serialize().unwrap();
        let back: Config = ron::from_str(&text).unwrap();
        let paths: Vec<_> = back
            .dock
            .unwrap()
            .iter_all_tabs()
            .map(|(_, t)| t.path.clone())
            .collect();
        assert_eq!(paths.len(), 2);
        assert!(paths.contains(&PathBuf::from(r"C:\中文")));
    }
}
