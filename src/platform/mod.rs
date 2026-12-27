//! 平台相關功能。上層只使用這裡匯出的介面，不自行判斷平台。

use std::path::{Path, PathBuf};

use crate::i18n::t;

#[cfg(any(target_os = "macos", test))]
mod ds_store;
mod keys;
mod trash;
mod undo;
pub use keys::{COMMAND_PREFIX, Shortcut, hint, pressed, tip, typed};
pub use trash::{is_trash, restore_target, trash_name, trash_path};

/// 要顯示右鍵功能表的對象。
pub enum MenuTarget {
    /// 一或多個項目；搜尋結果可能來自不同的資料夾。
    Items(Vec<PathBuf>),
    /// 資料夾空白處。
    Background(PathBuf),
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as native;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use self::macos as native;
#[cfg(target_os = "macos")]
pub use self::macos::*;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use self::linux as native;
#[cfg(target_os = "linux")]
pub use self::linux::*;

// macOS 與 Linux 共用的檔案操作；各系統不同的部分由 `native` 提供。
#[cfg(not(windows))]
mod compress;
#[cfg(not(windows))]
mod fileops;
#[cfg(not(windows))]
mod transfer;
#[cfg(not(windows))]
pub use self::fileops::{delete, empty_trash, purge, rename, restore, transfer, undo};

/// 磁碟的空間，單位是位元組。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    /// 使用者還能用多少。
    pub free: u64,
    pub total: u64,
}

/// 退出磁碟，回傳跟著消失的磁碟（同一個 USB 磁碟可能有好幾個分割區）；失敗時回傳原因。
/// 會等到退出完成，只能在背景執行緒呼叫。
pub fn eject(drive: &Path) -> Result<Vec<PathBuf>, String> {
    let mut gone = drives();
    native::eject_drive(drive)?;
    let left = drives();
    gone.retain(|d| d != drive && !left.contains(d));
    gone.push(drive.to_path_buf());
    Ok(gone)
}

/// 監看中的資料夾；丟棄時停止監看。Windows 的版本在 `windows` 模組，磁碟要退出時會先放開。
#[cfg(not(windows))]
pub struct Watch {
    _watcher: notify::RecommendedWatcher,
}

#[cfg(not(windows))]
impl Watch {
    pub fn new(
        _folder: &Path,
        watcher: notify::RecommendedWatcher,
        _dirty: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        Self { _watcher: watcher }
    }
}

/// 建立「新增資料夾」，名稱重複時加上編號。
pub fn create_folder(parent: &Path) -> std::io::Result<PathBuf> {
    for number in 1..1000 {
        let name = match number {
            1 => t("新增資料夾").to_owned(),
            n => format!("{} ({n})", t("新增資料夾")),
        };
        let path = parent.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => {
                undo::record(vec![undo::Step::Created(path.clone())]);
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

/// 在介面裡繪製對話框；只有 Linux 需要，其他系統用自己的視窗。
#[cfg(not(target_os = "linux"))]
pub fn show_dialogs(_ctx: &eframe::egui::Context) {}

/// 介面裡有對話框等著回答，這時不處理快捷鍵。
#[cfg(not(target_os = "linux"))]
pub fn dialog_open() -> bool {
    false
}

/// 程式結束、視窗關閉之前呼叫；只有 Linux 有要先停下的工作。
#[cfg(not(target_os = "linux"))]
pub fn shutdown() {}

/// 自繪視窗外圍的陰影；其他系統由系統繪製。
#[cfg(not(target_os = "linux"))]
pub fn window_shadow(_ctx: &eframe::egui::Context, _visible: bool) {}

/// 系統設定的視窗按鈕位置，例如 `close:minimize,maximize`；只有 Linux 需要。
#[cfg(not(target_os = "linux"))]
pub fn button_layout() -> Option<String> {
    None
}

/// 系統主題的視窗按鈕圖示；只有 Linux 需要。
#[cfg(not(target_os = "linux"))]
pub fn caption_icon(_name: &str, _size: usize) -> Option<Pixels> {
    None
}

/// 讀不到垃圾桶時，可以開啟權限設定的網址；只有 macOS 需要。
#[cfg(not(target_os = "macos"))]
pub fn trash_permission_url() -> Option<&'static str> {
    None
}

/// 是否已加入應用程式選單；`None` 表示這個系統不需要。
#[cfg(not(target_os = "linux"))]
pub fn in_app_menu() -> Option<bool> {
    None
}

/// 加入應用程式選單或移除；只有 Linux 需要。
#[cfg(not(target_os = "linux"))]
pub fn set_app_menu(_on: bool) -> Result<(), String> {
    Ok(())
}

/// 系統產生的虛擬資料夾，或會重複列出整個磁碟的位置；搜尋上層資料夾時不進去。
pub fn is_virtual_folder(path: &Path) -> bool {
    let skipped: &[&str] = if cfg!(target_os = "linux") {
        &["/proc", "/sys", "/dev"]
    } else if cfg!(target_os = "macos") {
        &["/System/Volumes", "/dev"]
    } else {
        &[]
    };
    skipped.iter().any(|s| path == Path::new(s))
}

/// 啟動時呼叫：執行檔搬了位置時更新系統的設定。macOS 以識別碼尋找程式，不必更新。
#[cfg(target_os = "macos")]
pub fn update_folder_handler() -> Result<(), String> {
    Ok(())
}

/// 把資料夾交給已開啟的視窗；回傳 `false` 表示要自己開視窗。macOS 由系統直接交給開著的 mfm。
#[cfg(target_os = "macos")]
pub fn hand_off(_folder: Option<&Path>) -> bool {
    false
}

/// 預覽窗格裡文件（PDF、Office 等）的邊長。Linux 的圖都是內容，用看得清楚字的大小。
pub const DOCUMENT_PREVIEW: usize = if cfg!(target_os = "linux") { 1024 } else { 320 };

/// 用系統預設程式開啟網址（Windows 的版本在 `windows` 模組）。
#[cfg(not(windows))]
pub fn open_url(url: &str) {
    {
        let program = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        if let Ok(mut child) = std::process::Command::new(program).arg(url).spawn() {
            std::thread::spawn(move || child.wait());
        }
    }
}

/// 圖表（Mermaid）量字寬與繪字用的系統字型檔內容；`cjk` 取中文後備字型。
#[cfg(not(target_os = "linux"))]
pub fn diagram_font(cjk: bool) -> Option<Vec<u8>> {
    let candidates: &[&str] = match (cfg!(windows), cjk) {
        (true, false) => &[r"C:\Windows\Fonts\consola.ttf"],
        (true, true) => &[r"C:\Windows\Fonts\msjh.ttc"],
        (false, false) => &["/System/Library/Fonts/Menlo.ttc"],
        (false, true) => &[
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/STHeiti Light.ttc",
        ],
    };
    candidates.iter().find_map(|path| std::fs::read(path).ok())
}

/// `sources` 是否都和 `folder` 在同一個磁碟。只看路徑，不存取磁碟。
#[cfg(windows)]
pub fn same_volume(sources: &[PathBuf], folder: &Path) -> bool {
    let volume = |path: &Path| match path.components().next()? {
        std::path::Component::Prefix(prefix) => {
            Some(prefix.as_os_str().to_string_lossy().to_lowercase())
        }
        _ => None,
    };
    sources.iter().all(|s| volume(s) == volume(folder))
}

/// `sources` 是否都和 `folder` 在同一個磁碟；查不到時當成不同磁碟（複製比較安全）。
///
/// 拖曳移動時會不斷呼叫，短時間內重複的查詢沿用上次的結果。
#[cfg(not(windows))]
pub fn same_volume(sources: &[PathBuf], folder: &Path) -> bool {
    use std::cell::RefCell;
    use std::os::unix::fs::MetadataExt;
    use std::time::{Duration, Instant};

    type Query = (Vec<PathBuf>, PathBuf);
    thread_local! {
        static LAST: RefCell<Option<(Query, Instant, bool)>> = const { RefCell::new(None) };
    }
    // 同一個資料夾裡的項目只需要查一次
    let mut parents: Vec<PathBuf> = sources
        .iter()
        .map(|s| s.parent().unwrap_or(s).to_path_buf())
        .collect();
    parents.sort_unstable();
    parents.dedup();
    let query = (parents, folder.to_path_buf());
    let known = LAST.with_borrow(|last| match last {
        Some((q, at, same)) if *q == query && at.elapsed() < Duration::from_secs(2) => Some(*same),
        _ => None,
    });
    if let Some(same) = known {
        return same;
    }
    let device = |path: &Path| path.metadata().ok().map(|m| m.dev());
    let target = device(folder);
    let same = target.is_some() && query.0.iter().all(|p| device(p) == target);
    LAST.set(Some((query, Instant::now(), same)));
    same
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn compares_volumes() {
        let temp = std::env::temp_dir();
        assert!(same_volume(&[temp.join("a"), temp.join("b")], &temp));
        // `/dev` 一定是另一個檔案系統
        assert!(!same_volume(&[temp.join("a")], Path::new("/dev")));
        assert!(!same_volume(&[temp.join("a")], Path::new("/不存在")));
    }
}
