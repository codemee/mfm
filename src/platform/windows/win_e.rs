//! mfm 開著時自己接手 `Win+E`。
//!
//! 較新的 Windows 11 按下 `Win+E` 時直接開檔案總管，不再執行登錄檔裡的動作（見 `folder_handler`），
//! 只能攔截按鍵。只在設定了「用 mfm 開啟資料夾」時攔截，其他按鍵一律原樣放行。

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Devices::HumanInterfaceDevice::{
    HID_USAGE_GENERIC_KEYBOARD, HID_USAGE_PAGE_GENERIC,
};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, HOT_KEY_MODIFIERS, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, KEYEVENTF_KEYUP, MOD_WIN, RegisterHotKey, SendInput, VIRTUAL_KEY, VK_CONTROL,
    VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_REMOVE, RegisterRawInputDevices};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG, PostThreadMessageW,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP, WM_HOTKEY, WM_KEYDOWN,
    WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

/// 掛鉤攔到 `Win+E`。
const PRESSED: u32 = WM_APP;

/// 沒有對應任何功能的按鍵。
///
/// 系統只讓使用者剛操作過的程式把視窗帶到最前面，攔截按鍵不算，收到快速鍵才算。
/// 所以把這個按鍵登記成快速鍵，攔到 `Win+E` 後自己送出它。多個 mfm 同時開著時，
/// 只有一個登記得到，由它帶出最近使用的視窗。
const UNUSED: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);

/// 攔截按鍵的執行緒編號；沒有攔截時是 `None`。
static THREAD: Mutex<Option<u32>> = Mutex::new(None);
/// 正按著被攔下的 E，放開之前的重複按下與放開都要一併攔下。
static HELD: AtomicBool = AtomicBool::new(false);

/// 開始或停止攔截；狀態沒變時什麼都不做。
pub(super) fn set(on: bool) {
    let Ok(mut thread) = THREAD.lock() else {
        return;
    };
    match (*thread, on) {
        (None, true) => {
            let (send, receive) = std::sync::mpsc::channel();
            std::thread::spawn(move || run(&send));
            *thread = receive.recv().ok();
        }
        (Some(id), false) => {
            unsafe {
                let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            *thread = None;
        }
        _ => {}
    }
}

/// 專用的執行緒：系統等掛鉤回答時會卡住所有鍵盤輸入，不能受介面繪製影響。
fn run(ready: &std::sync::mpsc::Sender<u32>) {
    stop_raw_keyboard();
    unsafe {
        let module = GetModuleHandleW(None).ok().map(Into::into);
        let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), module, 0) else {
            return;
        };
        let _ = ready.send(GetCurrentThreadId());
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            match message.message {
                PRESSED => {
                    // 登記的那個 mfm 可能已經關閉，每次都試著接手；Win 可能已經放開，兩種都要
                    for (id, modifiers) in [(1, MOD_WIN), (2, HOT_KEY_MODIFIERS(0))] {
                        let _ = RegisterHotKey(None, id, modifiers, u32::from(UNUSED.0));
                    }
                    // 也讓系統知道 Win 和別的按鍵一起按過，放開時不打開開始功能表
                    tap(UNUSED);
                }
                WM_HOTKEY => super::handoff::show_latest(),
                _ => {}
            }
        }
        let _ = UnhookWindowsHookEx(hook);
    }
}

/// winit 登記了鍵盤的原始輸入，這樣的視窗在最前面時，系統不會呼叫低階鍵盤掛鉤。
/// 介面的按鍵來自一般的視窗訊息，用不到它。
fn stop_raw_keyboard() {
    let keyboard = RAWINPUTDEVICE {
        usUsagePage: HID_USAGE_PAGE_GENERIC,
        usUsage: HID_USAGE_GENERIC_KEYBOARD,
        dwFlags: RIDEV_REMOVE,
        hwndTarget: Default::default(),
    };
    unsafe {
        let _ = RegisterRawInputDevices(&[keyboard], size_of::<RAWINPUTDEVICE>() as u32);
    }
}

fn tap(key: VIRTUAL_KEY) {
    let input = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let inputs = [input(KEYBD_EVENT_FLAGS(0)), input(KEYEVENTF_KEYUP)];
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

unsafe extern "system" fn keyboard(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: 系統保證在呼叫期間有效
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if key.vkCode == u32::from(b'E') && intercept(wparam.0 as u32) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// 處理 E 鍵；回傳要不要攔下。
fn intercept(message: u32) -> bool {
    match message {
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if HELD.load(Ordering::Relaxed) {
                return true;
            }
            let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0;
            let others = down(VK_CONTROL) || down(VK_SHIFT) || down(VK_MENU);
            if others || !(down(VK_LWIN) || down(VK_RWIN)) {
                return false;
            }
            // 可能剛在另一個視窗取消，視窗最小化時還沒停止攔截
            if super::opens_folders() != Some(true) {
                return false;
            }
            HELD.store(true, Ordering::Relaxed);
            unsafe {
                let _ = PostThreadMessageW(GetCurrentThreadId(), PRESSED, WPARAM(0), LPARAM(0));
            }
            true
        }
        WM_KEYUP | WM_SYSKEYUP => HELD.swap(false, Ordering::Relaxed),
        _ => false,
    }
}
