mod clipboard;
mod context_menu;
mod dragdrop;
mod dragimage;
mod eject;
mod fileops;
mod folder_handler;
mod frame;
mod handoff;
mod hook;
mod icons;
mod pidl;
mod quickaccess;
mod recyclebin;
mod removal;
mod thumbnail;
mod win_e;
mod winicon;

use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK, MessageBoxW, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR, w};

pub use clipboard::{
    clipboard_clear, clipboard_cut, clipboard_get, clipboard_sequence, clipboard_set,
};
pub use context_menu::ContextMenu;
pub use dragdrop::start_drag;
pub(super) use eject::eject_drive;
pub use eject::{can_eject, space};
pub use fileops::{delete, empty_trash, purge, rename, restore, transfer, undo};
pub use folder_handler::{opens_folders, set_opens_folders, update_folder_handler};
pub use frame::{max_button_hovered, set_max_button};
pub use handoff::{hand_off, take_folders};
pub use hook::take_paste_request;
pub use icons::{drives, file_icon, shell_info};
pub use quickaccess::quick_access;
pub use recyclebin::{trash_folders, trash_has_items, trash_icon, trash_items};
pub use removal::Watch;
pub use thumbnail::{content_thumbnail, decode_ansi, is_online_only, large_icon, thumbnail};
pub use winicon::apply_once as apply_window_icon;

/// 寬、高與 RGBA 像素。
pub type Pixels = (usize, usize, Vec<u8>);

static MAIN_WINDOW: AtomicIsize = AtomicIsize::new(0);

/// 主視窗建立後呼叫一次。
pub fn init(frame: &impl HasWindowHandle, ctx: &egui::Context) {
    if let Ok(RawWindowHandle::Win32(handle)) = frame.window_handle().map(|h| h.as_raw()) {
        MAIN_WINDOW.store(handle.hwnd.get(), Ordering::Relaxed);
        hook::install(main_window(), ctx.clone());
        dragdrop::register(main_window(), ctx.clone());
        frame::install(handle.hwnd.get(), ctx.clone());
        // 前面都掛好了才能接手
        handoff::install(main_window());
    }
}

fn main_window() -> HWND {
    match MAIN_WINDOW.load(Ordering::Relaxed) {
        0 => clipboard::NO_WINDOW,
        handle => HWND(handle as *mut _),
    }
}

/// 轉成以 NUL 結尾的 UTF-16。
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

pub fn is_hidden(_name: &str, meta: &std::fs::Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 != 0
}

/// 是否當成資料夾瀏覽。
pub fn is_folder(_path: &Path, meta: &std::fs::Metadata) -> bool {
    meta.is_dir()
}

/// 顯示訊息，不等待使用者關閉。
pub fn message(title: String, detail: String) {
    std::thread::spawn(move || unsafe {
        MessageBoxW(
            Some(main_window()),
            &HSTRING::from(detail),
            &HSTRING::from(title),
            MB_OK | MB_ICONWARNING,
        );
    });
}

/// 用系統預設程式開啟。啟動外部程式可能耗時，放到背景執行緒。
pub fn open(path: &Path) {
    shell_open(wide(path), path.parent().map(wide));
}

/// 用系統預設程式開啟網址。
pub fn open_url(url: &str) {
    shell_open(wide(Path::new(url)), None);
}

fn shell_open(file: Vec<u16>, dir: Option<Vec<u16>>) {
    std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
            SW_SHOWNORMAL,
        );
        if com.is_ok() {
            CoUninitialize();
        }
    });
}

/// 主工具列左邊要留給系統視窗按鈕的寬度。
pub fn title_bar_inset() -> f32 {
    0.0
}

/// 雙擊工具列空白處；回傳 `false` 表示由介面切換最大化。
pub fn title_bar_double_clicked() -> bool {
    false
}
