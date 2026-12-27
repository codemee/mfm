//! macOS 平台層。

mod archive;
mod clipboard;
mod context_menu;
pub(super) mod copy;
pub(super) mod dialogs;
mod dragdrop;
mod eject;
mod fileops;
mod folder_handler;
mod hook;
mod icons;
mod main_loop;
mod open_event;
mod places;
mod responder;
mod text;
mod thumbnail;
mod title_bar;

use std::cell::RefCell;
use std::path::Path;

use eframe::egui;
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSView, NSWindow, NSWorkspace};
use objc2_foundation::{NSNumber, NSURL, NSURLIsPackageKey};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(super) use archive::command as archive_command;
pub use clipboard::{
    clipboard_clear, clipboard_cut, clipboard_get, clipboard_sequence, clipboard_set,
};
pub use context_menu::ContextMenu;
pub use dialogs::message;
pub use dragdrop::start_drag;
pub(super) use eject::eject_drive;
pub use eject::{can_eject, space};
pub(super) use fileops::{trash, untrashed, with_pool};
pub use fileops::{trash_folders, trash_has_items, trash_items, trash_permission_url};
pub use folder_handler::{opens_folders, set_opens_folders};
pub use hook::take_paste_request;
pub use icons::{file_icon, shell_info, trash_icon};
pub use open_event::{listen as listen_for_folders, take_folders};
pub use places::{drives, quick_access};
pub use text::decode_ansi;
pub use thumbnail::{content_thumbnail, is_online_only, large_icon, thumbnail};
pub use title_bar::{title_bar_double_clicked, title_bar_inset};

use super::transfer;
use crate::i18n::{fill, t};

pub fn is_hidden(name: &str, meta: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    name.starts_with('.') || meta.st_flags() & libc::UF_HIDDEN != 0
}

/// 是否當成資料夾瀏覽；`.app` 等套件雖然是目錄，操作上是一個檔案。
pub fn is_folder(path: &Path, meta: &std::fs::Metadata) -> bool {
    meta.is_dir() && !is_package(path)
}

/// 用系統預設程式開啟。啟動外部程式可能耗時，放到背景執行緒。
pub fn open(path: &Path) {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let opened = file_url(&path).is_some_and(|u| NSWorkspace::sharedWorkspace().openURL(&u));
        if !opened {
            let name = transfer::display_name(&path);
            dialogs::message(
                fill("無法打開「{name}」", &[("name", name)]),
                t("沒有可以打開它的應用程式，或檔案已經不存在。").to_owned(),
            );
        }
    });
}

/// 寬、高與 RGBA 像素。
pub type Pixels = (usize, usize, Vec<u8>);

thread_local! {
    /// 主視窗；只在主執行緒存取。
    static MAIN_WINDOW: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
}

/// 主視窗建立後呼叫一次。
pub fn init(frame: &impl HasWindowHandle, ctx: &egui::Context) {
    let Ok(RawWindowHandle::AppKit(handle)) = frame.window_handle().map(|h| h.as_raw()) else {
        return;
    };
    // SAFETY: winit 給的是有效的 NSView，而且這裡是主執行緒
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    if let Some(window) = view.window() {
        hook::install(window.windowNumber(), ctx.clone());
        if let Some(mtm) = MainThreadMarker::new() {
            responder::install(view, mtm);
            dragdrop::install(view, mtm);
        }
        MAIN_WINDOW.set(Some(window));
        if let Some(mtm) = MainThreadMarker::new() {
            title_bar::attach(true, mtm);
        }
    }
}

pub fn set_max_button(_rect: eframe::egui::Rect, _pixels_per_point: f32) {}

pub fn max_button_hovered() -> bool {
    false
}

pub fn apply_window_icon() {}

/// 主視窗；只能在主執行緒取得。
fn main_window() -> Option<Retained<NSWindow>> {
    MAIN_WINDOW.with_borrow(|window| window.clone())
}

/// 檔案路徑轉成 `NSURL`。
fn file_url(path: &Path) -> Option<Retained<NSURL>> {
    NSURL::from_file_path(path)
}

/// 看起來像單一檔案的資料夾（`.app` 等）。
pub(super) fn is_package(path: &Path) -> bool {
    // 套件一定有副檔名，一般資料夾不必多查
    if path.extension().is_none() || !path.is_dir() {
        return false;
    }
    let Some(url) = file_url(path) else {
        return false;
    };
    let mut value = None;
    // SAFETY: `NSURLIsPackageKey` 的值是 NSNumber
    let found = unsafe { url.getResourceValue_forKey_error(&mut value, NSURLIsPackageKey) };
    found.is_ok()
        && value
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .is_some_and(|v| v.boolValue())
}
