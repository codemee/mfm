//! Linux 平台層。右鍵功能表、系統剪貼簿、拖放、圖示與縮圖尚未實作。

mod clipboard;
pub(super) mod copy;
pub(super) mod dialogs;
mod trash;

use std::path::Path;

use super::MenuTarget;

pub use clipboard::{
    clipboard_clear, clipboard_cut, clipboard_get, clipboard_sequence, clipboard_set,
    take_paste_request,
};
pub use dialogs::{dialog_open, show_dialogs};
pub(super) use trash::trash;

/// 看起來像單一檔案的資料夾；Linux 沒有這種東西。
pub(super) fn is_package(_path: &Path) -> bool {
    false
}

/// macOS 的背景執行緒需要自動釋放池，這裡直接執行。
pub(super) fn with_pool(work: impl FnOnce()) {
    work();
}

pub fn is_hidden(name: &str, _meta: &std::fs::Metadata) -> bool {
    name.starts_with('.')
}

/// 是否當成資料夾瀏覽。
pub fn is_folder(_path: &Path, meta: &std::fs::Metadata) -> bool {
    meta.is_dir()
}

pub struct ContextMenu;

impl ContextMenu {
    pub fn new() -> Self {
        Self
    }

    pub fn show(&self, _target: MenuTarget, _extended: bool, _done: Box<dyn FnOnce(bool) + Send>) {}
}

pub fn open(path: &Path) {
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

pub fn file_icon(_path: &Path, _is_dir: bool) -> Option<(usize, usize, Vec<u8>)> {
    None
}

pub fn shell_info(path: &Path) -> Option<(String, Option<(usize, usize, Vec<u8>)>)> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    Some((name, None))
}

pub fn drives() -> Vec<std::path::PathBuf> {
    vec!["/".into()]
}

/// 寬、高與 RGBA 像素。
pub type Pixels = (usize, usize, Vec<u8>);

pub fn thumbnail(_path: &Path, _size: usize) -> Option<Pixels> {
    None
}

pub fn content_thumbnail(_path: &Path, _size: usize) -> Option<Pixels> {
    None
}

pub fn large_icon(_path: &Path, _size: usize) -> Option<Pixels> {
    None
}

pub fn is_online_only(_path: &Path) -> bool {
    false
}

pub fn decode_ansi(bytes: &[u8]) -> Option<String> {
    Some(String::from_utf8_lossy(bytes).into_owned())
}

pub fn quick_access() -> Vec<std::path::PathBuf> {
    Vec::new()
}

/// 主視窗建立後呼叫一次。
pub fn init<T>(_frame: &T, ctx: &eframe::egui::Context) {
    dialogs::init(ctx);
    clipboard::init(ctx);
}

pub fn set_max_button(_rect: eframe::egui::Rect, _pixels_per_point: f32) {}

pub fn max_button_hovered() -> bool {
    false
}

/// 主工具列左邊要留給系統視窗按鈕的寬度。
pub fn title_bar_inset() -> f32 {
    0.0
}

/// 雙擊工具列空白處；回傳 `false` 表示由介面切換最大化。
pub fn title_bar_double_clicked() -> bool {
    false
}

pub fn apply_window_icon() {}

pub fn start_drag(_paths: Vec<std::path::PathBuf>) {}
