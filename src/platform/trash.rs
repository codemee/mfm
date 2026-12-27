//! 資源回收筒（macOS、Linux 為垃圾桶）在介面裡的位置，以及裡面的項目。
//!
//! 每個磁碟都有自己的回收筒，介面合成一份清單，用一個不存在的路徑代表它，
//! 頁籤的歷史、保存與還原因此不必另外處理。列出與清空由各平台執行。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::i18n::t;

/// 代表資源回收筒的路徑，寫法和系統的相同。
const LOCATION: &str = if cfg!(windows) {
    "::{645FF040-5081-101B-9F08-00AA002F954E}"
} else {
    "trash:///"
};

/// 資源回收筒裡的一個項目。
pub struct Trashed {
    /// 目前在回收筒裡的位置；檔名可能是系統另外取的。
    pub bin: PathBuf,
    pub name: String,
    /// 原本的位置；系統沒有記錄時為 `None`。
    pub from: Option<PathBuf>,
    pub deleted: Option<SystemTime>,
}

pub fn trash_path() -> &'static Path {
    Path::new(LOCATION)
}

pub fn is_trash(path: &Path) -> bool {
    path == trash_path()
}

pub fn trash_name() -> &'static str {
    if cfg!(windows) {
        t("資源回收筒")
    } else {
        t("垃圾桶")
    }
}

/// 不知道原本的位置時，還原到桌面。
pub fn restore_target(name: &str, from: Option<&Path>) -> PathBuf {
    if let Some(from) = from {
        return from.to_path_buf();
    }
    directories::UserDirs::new()
        .map(|dirs| dirs.desktop_dir().unwrap_or(dirs.home_dir()).to_path_buf())
        .unwrap_or_else(std::env::temp_dir)
        .join(name)
}
