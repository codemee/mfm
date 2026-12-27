#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod chrome;
mod config;
mod dnd;
mod feditor;
mod fs;
mod i18n;
mod launch;
mod layout;
mod platform;
mod preview;
mod search;
mod session;
mod settings;
mod sidebar;
mod tab;
mod tex;
mod theme;
mod thumbs;
mod views;

use eframe::egui;

fn main() -> eframe::Result {
    // 共用模組的介面字串也走 mfm 的翻譯表
    egui_kit_tr::set_translator(i18n::t);
    preview::set_markdown_host();
    // Intel 的 Vulkan 驅動在部分機器上會崩潰，預設改用 DX12；使用者仍可用 WGPU_BACKEND 覆寫。
    #[cfg(windows)]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        // SAFETY: 在任何其他執行緒啟動之前、於 main 開頭設定。
        unsafe { std::env::set_var("WGPU_BACKEND", "dx12") };
    }
    #[cfg(target_os = "linux")]
    platform::take_token();
    #[cfg(target_os = "macos")]
    platform::listen_for_folders();
    let launch = launch::Launch::parse(std::env::args_os().skip(1));
    if launch.reuses_window() {
        if platform::hand_off(launch.folder.as_deref()) {
            return Ok(());
        }
        // 目前資料夾可能就是要開啟的那一個，一直佔著會無法刪除或退出磁碟
        if let Some(dirs) = directories::UserDirs::new() {
            let _ = std::env::set_current_dir(dirs.home_dir());
        }
    }
    // 要還原的視窗已經由別的程序開啟
    let Some(start) = session::start(config::dir(), launch.window) else {
        return Ok(());
    };
    // macOS 執行時設定的圖示會蓋掉套件裡的 .icns，兩者要用同一張，Dock 上的大小才會一致。
    #[cfg(target_os = "macos")]
    let icon_png: &[u8] = include_bytes!("../assets/icon-macos.png");
    #[cfg(not(target_os = "macos"))]
    let icon_png: &[u8] = include_bytes!("../assets/icon.png");
    let icon = eframe::icon_data::from_png_bytes(icon_png).expect("內嵌的圖示一定讀得出來");
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("mfm")
            .with_icon(icon)
            // 主工具列兼任標題列
            .with_decorations(!chrome::CUSTOM)
            // 圓角外面要看得到後面的視窗
            .with_transparent(chrome::ROUNDED)
            // 以下三項只在 macOS 有作用：內容延伸到標題列底下，標題列不畫底色與文字
            .with_fullsize_content_view(chrome::TRANSPARENT)
            .with_titlebar_shown(!chrome::TRANSPARENT)
            .with_title_shown(!chrome::TRANSPARENT)
            // winit 內建的拖放拿不到游標位置，改由本程式自己註冊
            .with_drag_and_drop(false)
            .with_inner_size(start.window.window_size)
            .with_min_inner_size([480.0, 320.0]),
        ..Default::default()
    };
    eframe::run_native(
        "mfm",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, start, launch.folder)))),
    )
}
