//! Linux 平台層。

mod appearance;
mod archive;
mod clipboard;
mod context_menu;
pub(super) mod copy;
mod desktop_entry;
pub(super) mod dialogs;
mod dragdrop;
mod eject;
mod handoff;
mod icons;
mod launch;
mod places;
mod plugin;
mod shadow;
mod text;
mod thumbnail;
mod trash;
mod wayland;
mod x11;
mod xdg;
mod xdnd;

use std::path::Path;

pub(super) use archive::command as archive_command;
pub use clipboard::{
    clipboard_clear, clipboard_cut, clipboard_get, clipboard_sequence, clipboard_set,
    take_paste_request,
};
pub use context_menu::ContextMenu;
pub use desktop_entry::{
    in_app_menu, opens_folders, set_app_menu, set_opens_folders, update_folder_handler,
};
pub use dialogs::message;
pub use dragdrop::start_drag;
pub use eject::can_eject;
pub(super) use eject::eject_drive;
pub use handoff::{hand_off, take_folders, take_token};
pub use icons::{button_layout, caption_icon, file_icon, shell_info, trash_icon};
pub use launch::open;
pub use places::{drives, quick_access};
pub use text::decode_ansi;
pub use thumbnail::{content_thumbnail, is_online_only, large_icon, thumbnail};
pub(super) use trash::{trash, untrashed};
pub use trash::{trash_folders, trash_has_items, trash_items};

/// 有功能表或對話框等著回答，這時不處理快捷鍵。
pub fn dialog_open() -> bool {
    dialogs::dialog_open() || context_menu::menu_open()
}

/// 每一幀在其他介面之後呼叫，畫出功能表與對話框。
pub fn show_dialogs(ctx: &eframe::egui::Context) {
    context_menu::show_menu(ctx);
    dialogs::show_dialogs(ctx);
}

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

/// `path` 所在磁碟的空間。
pub fn space(path: &Path) -> Option<super::Space> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: 路徑是有效的字串；成功時系統會填滿 `info`
    let info = unsafe {
        if libc::statvfs(path.as_ptr(), info.as_mut_ptr()) != 0 {
            return None;
        }
        info.assume_init()
    };
    let space = super::Space {
        free: info.f_bavail * info.f_frsize,
        total: info.f_blocks * info.f_frsize,
    };
    // `/proc` 等虛擬資料夾沒有大小
    (space.total > 0).then_some(space)
}

/// 是否當成資料夾瀏覽。
pub fn is_folder(_path: &Path, meta: &std::fs::Metadata) -> bool {
    meta.is_dir()
}

/// 寬、高與 RGBA 像素。
pub type Pixels = (usize, usize, Vec<u8>);

/// 主視窗建立後呼叫一次。
pub fn init(frame: &eframe::CreationContext<'_>, ctx: &eframe::egui::Context) {
    launch::init();
    appearance::start(ctx);
    dialogs::init(ctx);
    clipboard::init(frame, ctx);
    // 前面都準備好了才能接手
    handoff::init(ctx);
}

/// 程式結束、視窗關閉之前呼叫。
pub fn shutdown() {
    handoff::stop();
    shadow::stop();
    clipboard::stop();
}

/// 每一幀呼叫：在視窗外圍畫陰影。`visible` 在視窗佔滿螢幕時為 `false`。
pub fn window_shadow(ctx: &eframe::egui::Context, visible: bool) {
    shadow::update(ctx, visible);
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

/// 圖表（Mermaid）量字寬與繪字用的字型檔內容；`cjk` 取中文後備字型。
pub fn diagram_font(cjk: bool) -> Option<Vec<u8>> {
    // 各發行版放的位置不同，先試常見的字型，再問系統的字型設定
    let (known, pattern): (&[&str], _) = if cjk {
        (
            &[
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            ],
            "sans:lang=zh-tw",
        )
    } else {
        (
            &["/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"],
            "DejaVu Sans Mono,Liberation Mono,monospace",
        )
    };
    if let Some(font) = known.iter().find_map(|path| std::fs::read(path).ok()) {
        return Some(font);
    }
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", pattern])
        .output()
        .ok()?;
    std::fs::read(String::from_utf8(output.stdout).ok()?).ok()
}
