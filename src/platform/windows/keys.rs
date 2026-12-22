//! 攔截貼上按鍵。
//!
//! egui 只在剪貼簿有文字或圖片時才回報 `Ctrl+V`；剪貼簿裡只有檔案時什麼事件都沒有，
//! 所以直接在主視窗的訊息上攔。

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN;

static PASTE: AtomicBool = AtomicBool::new(false);
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

pub(super) fn install(window: HWND, ctx: egui::Context) {
    let _ = CONTEXT.set(ctx);
    unsafe {
        let _ = SetWindowSubclass(window, Some(subclass), 1, 0);
    }
}

/// 上次呼叫之後是否按過貼上鍵。
pub fn take_paste_request() -> bool {
    PASTE.swap(false, Ordering::Relaxed)
}

unsafe extern "system" fn subclass(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // lparam 第 30 位元表示按住不放的自動重複
    if message == WM_KEYDOWN && wparam.0 == usize::from(b'V') && lparam.0 & (1 << 30) == 0 {
        let down = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
        if down(VK_CONTROL.0) && !down(VK_SHIFT.0) && !down(VK_MENU.0) {
            PASTE.store(true, Ordering::Relaxed);
            if let Some(ctx) = CONTEXT.get() {
                ctx.request_repaint();
            }
        }
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}
