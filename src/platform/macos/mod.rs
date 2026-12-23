//! macOS 平台層。

use std::path::Path;

use super::MenuTarget;

pub fn is_hidden(name: &str, _meta: &std::fs::Metadata) -> bool {
    name.starts_with('.')
}

pub struct ContextMenu;

impl ContextMenu {
    pub fn new() -> Self {
        Self
    }

    pub fn show(&self, _target: MenuTarget, _extended: bool, _done: Box<dyn FnOnce(bool) + Send>) {}
}

pub fn open(path: &Path) {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(path).spawn();
}

pub fn file_icon(_path: &Path, _is_dir: bool) -> Option<(usize, usize, Vec<u8>)> {
    None
}

pub fn shell_info(path: &Path) -> Option<(String, Option<(usize, usize, Vec<u8>)>)> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    Some((name, None))
}

/// macOS 的磁碟掛在 `/Volumes` 下。
pub fn drives() -> Vec<std::path::PathBuf> {
    let volumes: Vec<_> = std::fs::read_dir("/Volumes")
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    if volumes.is_empty() {
        vec!["/".into()]
    } else {
        volumes
    }
}

/// 寬、高與 RGBA 像素。
pub type Pixels = (usize, usize, Vec<u8>);

pub fn thumbnail(_path: &Path, _size: usize) -> Option<Pixels> {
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
    let target = path.with_file_name(name);
    // `rename` 會直接蓋掉同名檔案
    if target.symlink_metadata().is_err() {
        let _ = std::fs::rename(&path, target);
    }
    done();
}

pub fn start_drag(_paths: Vec<std::path::PathBuf>) {}
