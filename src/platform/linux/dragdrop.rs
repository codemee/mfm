//! 檔案拖放中，兩種視窗系統共用的部分。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui::{self, Pos2};

use super::{Pixels, clipboard, thumbnail};
use crate::dnd::{self, Effect, Keys};

/// 跟著滑鼠移動的圖示邊長。
const ICON: usize = 48;

/// 系統接手拖曳後，egui 收不到放開按鍵的事件，要補一個。
static RELEASE: AtomicBool = AtomicBool::new(false);

/// 開始把檔案拖出去。
pub fn start_drag(paths: Vec<PathBuf>) {
    if !paths.is_empty()
        && let Some(backend) = clipboard::backend()
    {
        backend.drag(paths);
    }
}

pub fn repaint() {
    if let Some(ctx) = clipboard::context() {
        ctx.request_repaint();
    }
}

/// 拖曳已經由系統接手。
pub fn drag_started() {
    RELEASE.store(true, Ordering::Relaxed);
    repaint();
}

/// 從 winit 接手拖進來的檔案；它只說有哪些檔案，不說在視窗的哪裡。
pub fn external(input: &mut egui::RawInput) {
    /// 上一幀有檔案在視窗上方。
    static HOVERING: AtomicBool = AtomicBool::new(false);
    let dropped = std::mem::take(&mut input.dropped_files);
    let hovering = !input.hovered_files.is_empty();
    let left = HOVERING.swap(hovering, Ordering::Relaxed) && !hovering;
    if dropped.is_empty() && !hovering {
        if left {
            leave();
        }
        return;
    }
    let Some((at, keys)) = clipboard::backend().and_then(|backend| backend.pointer()) else {
        return;
    };
    if dropped.is_empty() {
        let hovered = input.hovered_files.iter();
        let paths: Vec<_> = hovered.filter_map(|file| file.path.clone()).collect();
        // 裡面會要求重畫，拖曳期間每一幀都重新查詢位置
        hover(at, &paths, keys);
    } else {
        let dropped = dropped.iter();
        let paths = dropped.map(|file| file.path().to_path_buf());
        drop_at(at, paths.collect(), keys);
    }
}

/// 每一幀處理輸入之前呼叫。
pub fn adjust_input(input: &mut egui::RawInput) {
    if RELEASE.swap(false, Ordering::Relaxed) {
        input.events.push(egui::Event::PointerButton {
            // 在視窗外面放開，不會當成點擊任何東西
            pos: egui::pos2(-1.0, -1.0),
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        input.events.push(egui::Event::PointerGone);
    }
}

/// 拖曳時跟著滑鼠的圖示，預乘 alpha 的 RGBA。
pub fn icon(paths: &[PathBuf]) -> Option<Pixels> {
    thumbnail::large_icon(paths.first().map(PathBuf::as_path)?, ICON)
}

/// 指定搬移或複製時的按鍵，`dnd` 以 Windows 的按鍵表示。
pub const COPY: Keys = Keys {
    ctrl: true,
    shift: false,
};
pub const MOVE: Keys = Keys {
    ctrl: false,
    shift: true,
};

/// 滑鼠下的位置能不能放；不能放時取消標示。
pub fn hover(at: Pos2, paths: &[PathBuf], keys: Keys) -> Option<Effect> {
    let effect = dnd::hover(at, paths, keys);
    if effect.is_none() {
        dnd::reject();
    }
    repaint();
    effect
}

/// 放下；回傳是否接受。
pub fn drop_at(at: Pos2, paths: Vec<PathBuf>, keys: Keys) -> Option<Effect> {
    // 只收真正的檔案路徑
    let paths = paths.into_iter().filter(|p| Path::is_absolute(p)).collect();
    let effect = dnd::drop_at(at, paths, keys);
    repaint();
    effect
}

pub fn leave() {
    dnd::leave();
    repaint();
}
