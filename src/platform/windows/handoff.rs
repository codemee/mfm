//! 把要開啟的資料夾交給已經開著的 mfm 視窗，而不是每次都開新視窗。

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, GetPropW, GetWindowThreadProcessId, IsIconic,
    SMTO_ABORTIFHUNG, SW_RESTORE, SendMessageTimeoutW, SetForegroundWindow, SetPropW, ShowWindow,
    WM_COPYDATA,
};
use windows::core::{BOOL, PCWSTR, w};

/// 掛在主視窗上的屬性，用來認出 mfm 的視窗。
const PROPERTY: PCWSTR = w!("mfm.MainWindow");

/// `WM_COPYDATA` 的代號，避免誤收其他程式的資料。
const MESSAGE: usize = 0x6d66_6d01;

/// 等待另一個正在啟動的 mfm 多久，毫秒。
const STARTING: u32 = 10_000;

/// 等待視窗回應多久，毫秒。
const ANSWER: u32 = 5_000;

const SETTING_INTERVAL: Duration = Duration::from_secs(4);

static FOLDERS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// 啟動期間握著的 mutex：同時開好幾個資料夾時，後面的等第一個視窗出現再交給它。
static STARTUP: AtomicIsize = AtomicIsize::new(0);

/// 交給最近使用的 mfm 視窗並帶到最前面；`folder` 為 `None` 時只帶到最前面。
/// 回傳 `false` 表示沒有視窗接手，要自己開。
pub fn hand_off(folder: Option<&Path>) -> bool {
    unsafe {
        if let Ok(mutex) = CreateMutexW(None, false, w!(r"Local\mfm.Startup")) {
            let state = WaitForSingleObject(mutex, STARTING);
            if state == WAIT_OBJECT_0 || state == WAIT_ABANDONED {
                STARTUP.store(mutex.0 as isize, Ordering::Relaxed);
            } else {
                let _ = CloseHandle(mutex);
            }
        }
    }
    let sent = windows().into_iter().any(|window| send(window, folder));
    if sent {
        started();
    }
    sent
}

/// 把最近使用的 mfm 視窗帶到最前面。
pub(super) fn show_latest() {
    windows().into_iter().any(|window| send(window, None));
}

/// 主視窗已經可以接手，讓其他等待中的 mfm 繼續。要和 [`hand_off`] 在同一個執行緒呼叫。
fn started() {
    let mutex = STARTUP.swap(0, Ordering::Relaxed);
    if mutex != 0 {
        let mutex = HANDLE(mutex as *mut _);
        unsafe {
            let _ = ReleaseMutex(mutex);
            let _ = CloseHandle(mutex);
        }
    }
}

/// 所有 mfm 的主視窗，由上到下，也就是最近使用的在前。
fn windows() -> Vec<HWND> {
    unsafe extern "system" fn add(window: HWND, found: LPARAM) -> BOOL {
        unsafe {
            if !GetPropW(window, PROPERTY).is_invalid() {
                (*(found.0 as *mut Vec<HWND>)).push(window);
            }
        }
        true.into()
    }
    let mut found: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&raw mut found as isize));
    }
    found
}

fn send(window: HWND, folder: Option<&Path>) -> bool {
    let path: Vec<u16> = folder
        .map(|f| f.as_os_str().encode_wide().collect())
        .unwrap_or_default();
    let data = COPYDATASTRUCT {
        dwData: MESSAGE,
        cbData: (path.len() * 2) as u32,
        lpData: path.as_ptr() as *mut _,
    };
    let mut answer = 0;
    unsafe {
        // 使用者剛操作過的是這個行程，要把「可以跳到最前面」的權利讓給對方
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        let _ = AllowSetForegroundWindow(process);
        let done = SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&raw const data as isize),
            SMTO_ABORTIFHUNG,
            ANSWER,
            Some(&mut answer),
        );
        done.0 != 0 && answer == 1
    }
}

/// 主視窗建立後呼叫：從現在起可以接收資料夾。
pub(super) fn install(window: HWND) {
    unsafe {
        let _ = SetPropW(window, PROPERTY, Some(HANDLE(window.0)));
    }
    started();
}

/// 處理 `WM_COPYDATA`；不是 mfm 送來的回傳 `None`。
pub(super) fn receive(window: HWND, lparam: LPARAM) -> Option<LRESULT> {
    // SAFETY: 系統把資料複製到這個行程，在訊息處理期間有效
    let path = unsafe {
        let data = (lparam.0 as *const COPYDATASTRUCT).as_ref()?;
        if data.dwData != MESSAGE {
            return None;
        }
        let length = data.cbData as usize / 2;
        if length == 0 || data.lpData.is_null() {
            OsString::new()
        } else {
            // 不保證對齊
            let units: Vec<u16> = (0..length)
                .map(|i| data.lpData.cast::<u16>().add(i).read_unaligned())
                .collect();
            OsString::from_wide(&units)
        }
    };
    if !path.is_empty()
        && let Ok(mut folders) = FOLDERS.lock()
    {
        folders.push(path.into());
    }
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
    Some(LRESULT(1))
}

/// 設定可能由其他 mfm 視窗更改，隔一段時間看一次，決定要不要接手 `Win+E`。
fn watch_setting() {
    static CHECKED: Mutex<Option<Instant>> = Mutex::new(None);
    if let Ok(mut checked) = CHECKED.lock()
        && checked.is_none_or(|at| at.elapsed() >= SETTING_INTERVAL)
    {
        *checked = Some(Instant::now());
        super::win_e::set(super::opens_folders() == Some(true));
    }
}

/// 上次呼叫之後收到的資料夾；每一幀呼叫。
pub fn take_folders(_ctx: &eframe::egui::Context) -> Vec<PathBuf> {
    watch_setting();
    FOLDERS
        .lock()
        .map(|mut folders| std::mem::take(&mut *folders))
        .unwrap_or_default()
}
