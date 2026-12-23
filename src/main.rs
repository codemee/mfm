#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod dnd;
mod fs;
mod layout;
mod platform;
mod preview;
mod sidebar;
mod tab;
mod theme;
mod thumbs;
mod views;

use eframe::egui;

fn main() -> eframe::Result {
    // Intel 的 Vulkan 驅動在部分機器上會崩潰，預設改用 DX12；使用者仍可用 WGPU_BACKEND 覆寫。
    #[cfg(windows)]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        // SAFETY: 在任何其他執行緒啟動之前、於 main 開頭設定。
        unsafe { std::env::set_var("WGPU_BACKEND", "dx12") };
    }
    let config = config::Config::load();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("mfm")
            // winit 內建的拖放拿不到游標位置，改由本程式自己註冊
            .with_drag_and_drop(false)
            .with_inner_size(config.window_size)
            .with_min_inner_size([480.0, 320.0]),
        ..Default::default()
    };
    eframe::run_native(
        "mfm",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, config)))),
    )
}
