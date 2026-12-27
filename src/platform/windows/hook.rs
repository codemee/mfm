//! 主視窗的訊息掛鉤：攔截貼上按鍵，以及在訊息迴圈中啟動拖曳。
//!
//! egui 只在剪貼簿有文字或圖片時才回報 `Ctrl+V`；剪貼簿裡只有檔案時什麼事件都沒有，
//! 所以直接在主視窗的訊息上攔。

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, RegisterWindowMessageW, WM_COPYDATA, WM_DEVICECHANGE, WM_KEYDOWN,
};
use windows::core::w;

static PASTE: AtomicBool = AtomicBool::new(false);
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

fn drag_message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("mfm.StartDrag")) })
}

/// 排一個「開始拖曳」訊息給主視窗。
pub(super) fn post_drag() {
    unsafe {
        let _ = PostMessageW(
            Some(super::main_window()),
            drag_message(),
            WPARAM(0),
            LPARAM(0),
        );
    }
}

pub(super) fn install(window: HWND, ctx: egui::Context) {
    let _ = CONTEXT.set(ctx);
    unsafe {
        let _ = SetWindowSubclass(window, Some(subclass), 1, 0);
    }
}

pub(super) fn repaint() {
    if let Some(ctx) = CONTEXT.get() {
        ctx.request_repaint();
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
    if message == drag_message() {
        super::dragdrop::run_drag(window);
        return LRESULT(0);
    }
    if message == WM_COPYDATA
        && let Some(result) = super::handoff::receive(window, lparam)
    {
        repaint();
        return result;
    }
    if message == WM_DEVICECHANGE {
        super::removal::device_change(wparam, lparam);
    }
    // lparam 第 30 位元表示按住不放的自動重複
    if message == WM_KEYDOWN && wparam.0 == usize::from(b'V') && lparam.0 & (1 << 30) == 0 {
        let down = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
        if down(VK_CONTROL.0) && !down(VK_SHIFT.0) && !down(VK_MENU.0) {
            PASTE.store(true, Ordering::Relaxed);
            repaint();
        }
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}
