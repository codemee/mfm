//! 讓主工具列兼任標題列：系統標題列透明，紅黃綠按鈕仍由系統繪製與排列。
//!
//! 系統會把按鈕放在 28 點高的標題列中央，比工具列偏上；自己移動按鈕又會在重排時被放回去。
//! 改為掛一條空的 `NSToolbar`（`unifiedCompact`），標題列跟著加高，按鈕由系統置中在
//! 離上緣約 20 點的地方，工具列再配合這個高度。做法與 FEditor 相同。

use std::cell::Cell;

use objc2::MainThreadMarker;
use objc2_app_kit::{NSTitlebarSeparatorStyle, NSToolbar, NSWindowStyleMask, NSWindowToolbarStyle};
use objc2_foundation::{NSUserDefaults, ns_string};

use super::main_loop::on_main;
use super::main_window;

/// 留給紅黃綠按鈕的寬度。
const BUTTONS_WIDTH: f32 = 78.0;

thread_local! {
    /// 是否已經掛上空的工具列。
    static ATTACHED: Cell<bool> = const { Cell::new(false) };
}

/// 掛上或拿掉空的工具列。
pub(super) fn attach(on: bool, mtm: MainThreadMarker) {
    let Some(window) = main_window() else {
        return;
    };
    ATTACHED.set(on);
    if !on {
        window.setToolbar(None);
        return;
    }
    let toolbar = NSToolbar::initWithIdentifier(mtm.alloc(), ns_string!("mfm.titlebar"));
    window.setToolbar(Some(&toolbar));
    window.setToolbarStyle(NSWindowToolbarStyle::UnifiedCompact);
    window.setTitlebarSeparatorStyle(NSTitlebarSeparatorStyle::None);
}

/// 主工具列左邊要空出的寬度，每一幀呼叫。全螢幕時沒有按鈕，不用留。
pub fn title_bar_inset() -> f32 {
    // egui 的全螢幕旗標不一定反映 macOS 原生的全螢幕，直接問視窗
    let fullscreen =
        main_window().is_some_and(|w| w.styleMask().contains(NSWindowStyleMask::FullScreen));
    if ATTACHED.get() == fullscreen {
        // 全螢幕時系統會把空的工具列當成自動滑出的覆蓋層，蓋住我們的按鈕，所以要拿掉
        ATTACHED.set(!fullscreen);
        on_main(move |mtm| attach(!fullscreen, mtm));
    }
    if fullscreen { 0.0 } else { BUTTONS_WIDTH }
}

#[derive(Debug, PartialEq)]
enum DoubleClick {
    Zoom,
    Minimize,
    Nothing,
}

/// 「系統設定 → 桌面與 Dock → 按兩下視窗標題列」的值；沒有設定過就是縮放。
/// 「填滿」沒有公開的 API，而 mfm 的視窗縮放時就會填滿可用範圍，當成縮放。
fn double_click(setting: Option<&str>) -> DoubleClick {
    match setting {
        Some("Minimize") => DoubleClick::Minimize,
        Some("None") => DoubleClick::Nothing,
        _ => DoubleClick::Zoom,
    }
}

/// 雙擊工具列空白處。回傳 `true` 表示已經處理。
pub fn title_bar_double_clicked() -> bool {
    let setting = NSUserDefaults::standardUserDefaults()
        .stringForKey(ns_string!("AppleActionOnDoubleClick"))
        .map(|s| s.to_string());
    let action = double_click(setting.as_deref());
    // 縮放會立刻送出視窗事件，不能在繪製途中做
    on_main(move |_| {
        let Some(window) = main_window() else {
            return;
        };
        match action {
            DoubleClick::Zoom => window.performZoom(None),
            DoubleClick::Minimize => window.performMiniaturize(None),
            DoubleClick::Nothing => {}
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_click_follows_the_system_setting() {
        assert_eq!(double_click(None), DoubleClick::Zoom);
        assert_eq!(double_click(Some("Maximize")), DoubleClick::Zoom);
        assert_eq!(double_click(Some("Fill")), DoubleClick::Zoom);
        assert_eq!(double_click(Some("Minimize")), DoubleClick::Minimize);
        assert_eq!(double_click(Some("None")), DoubleClick::Nothing);
    }
}
