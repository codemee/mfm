//! 尚未實作原生整合的平台。

use std::path::Path;

use super::MenuTarget;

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

type Done = Box<dyn FnOnce() + Send>;

pub fn init<T>(_frame: &T, _ctx: &eframe::egui::Context) {}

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

pub fn take_paste_request() -> bool {
    false
}

pub fn clipboard_set(_paths: &[std::path::PathBuf], _cut: bool) -> bool {
    false
}

pub fn clipboard_get() -> Option<(Vec<std::path::PathBuf>, bool)> {
    None
}

/// 「剪下」中的檔案。
pub fn clipboard_cut() -> Vec<std::path::PathBuf> {
    Vec::new()
}

pub fn clipboard_clear() {}

pub fn clipboard_sequence() -> u32 {
    0
}

pub fn delete(_paths: Vec<std::path::PathBuf>, _permanent: bool, done: Done) {
    done();
}

pub fn transfer(
    _paths: Vec<std::path::PathBuf>,
    _folder: std::path::PathBuf,
    _moving: bool,
    done: Done,
) {
    done();
}

pub fn rename(path: std::path::PathBuf, name: String, done: Done) {
    let _ = std::fs::rename(&path, path.with_file_name(name));
    done();
}

pub fn start_drag(_paths: Vec<std::path::PathBuf>) {}
