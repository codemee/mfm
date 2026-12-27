//! 磁碟要被退出時放開它。
//!
//! 監看資料夾時一直開著那個資料夾，磁碟會因此無法退出。系統在退出前會詢問登記過的視窗，
//! 這時停止監看；從其他 mfm 視窗、檔案總管或工作列退出時也一樣。沒有退成時恢復監看。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use notify::{Config, RecommendedWatcher, Watcher};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DBT_CUSTOMEVENT, DBT_DEVICEQUERYREMOVE, DBT_DEVICEQUERYREMOVEFAILED, DBT_DEVICEREMOVECOMPLETE,
    DBT_DEVTYP_HANDLE, DEV_BROADCAST_HANDLE, DEV_BROADCAST_HDR, DEVICE_NOTIFY_WINDOW_HANDLE,
    GUID_IO_VOLUME_LOCK, GUID_IO_VOLUME_LOCK_FAILED, GUID_IO_VOLUME_UNLOCK, HDEVNOTIFY,
    RegisterDeviceNotificationW, UnregisterDeviceNotification,
};
use windows::core::PCWSTR;

use super::eject::{can_eject, letter};

/// 沒有退成時等多久才恢復監看：退出的一方通常會馬上再試，太早恢復又會擋住它。
const RESUME_DELAY: Duration = Duration::from_secs(2);

type Slot = Mutex<Option<RecommendedWatcher>>;

/// 監看中的資料夾；丟棄時停止監看。
pub struct Watch {
    _watcher: Arc<Slot>,
}

struct Watched {
    letter: char,
    folder: PathBuf,
    watcher: Weak<Slot>,
    dirty: Arc<AtomicBool>,
}

/// 向系統登記過、退出前會收到通知的磁碟。
struct Registered {
    letter: char,
    /// 登記用的磁碟根目錄；答應退出時要關閉。
    root: isize,
    notification: isize,
    /// 系統問過幾次能不能退出。
    asked: u32,
}

static WATCHED: Mutex<Vec<Watched>> = Mutex::new(Vec::new());
static REGISTERED: Mutex<Vec<Registered>> = Mutex::new(Vec::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Watch {
    /// `watcher` 已經開始監看 `folder`；要重讀時設定 `dirty`。會存取磁碟，在背景執行緒呼叫。
    pub fn new(folder: &Path, watcher: RecommendedWatcher, dirty: Arc<AtomicBool>) -> Self {
        let watcher = Arc::new(Mutex::new(Some(watcher)));
        if let Some(letter) = letter(folder)
            && can_eject(Path::new(&format!("{letter}:\\")))
        {
            track(letter, folder, &watcher, dirty);
            register(super::main_window(), letter);
        }
        Self { _watcher: watcher }
    }
}

fn track(letter: char, folder: &Path, watcher: &Arc<Slot>, dirty: Arc<AtomicBool>) {
    let mut watched = lock(&WATCHED);
    watched.retain(|w| w.watcher.strong_count() > 0);
    watched.push(Watched {
        letter,
        folder: folder.to_path_buf(),
        watcher: Arc::downgrade(watcher),
        dirty,
    });
}

fn register(window: HWND, letter: char) {
    if lock(&REGISTERED).iter().any(|r| r.letter == letter) {
        return;
    }
    if window.is_invalid() {
        return;
    }
    let root = super::wide(Path::new(&format!("{letter}:\\")));
    unsafe {
        let Ok(root) = CreateFileW(
            PCWSTR(root.as_ptr()),
            FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        ) else {
            return;
        };
        let filter = DEV_BROADCAST_HANDLE {
            dbch_size: size_of::<DEV_BROADCAST_HANDLE>() as u32,
            dbch_devicetype: DBT_DEVTYP_HANDLE.0,
            dbch_handle: root,
            ..Default::default()
        };
        let notification = RegisterDeviceNotificationW(
            HANDLE(window.0),
            (&raw const filter).cast(),
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );
        let Ok(notification) = notification else {
            let _ = CloseHandle(root);
            return;
        };
        let entry = Registered {
            letter,
            root: root.0 as isize,
            notification: notification.0 as isize,
            asked: 0,
        };
        let mut registered = lock(&REGISTERED);
        // 兩個頁籤同時開啟同一個磁碟時只留一個
        if registered.iter().any(|r| r.letter == letter) {
            drop(registered);
            unregister(entry);
        } else {
            registered.push(entry);
        }
    }
}

fn close_root(entry: &mut Registered) {
    let root = std::mem::take(&mut entry.root);
    if root != 0 {
        let _ = unsafe { CloseHandle(HANDLE(root as *mut _)) };
    }
}

fn unregister(mut entry: Registered) {
    close_root(&mut entry);
    let _ = unsafe { UnregisterDeviceNotification(HDEVNOTIFY(entry.notification as *mut _)) };
}

/// 停止監看這個磁碟，回傳時資料夾都已經關閉。
fn release(letter: char) {
    let found: Vec<(PathBuf, Arc<Slot>)> = lock(&WATCHED)
        .iter()
        .filter(|w| w.letter == letter)
        .filter_map(|w| Some((w.folder.clone(), w.watcher.upgrade()?)))
        .collect();
    for (folder, slot) in found {
        if let Some(mut watcher) = lock(&slot).take() {
            // 停止監看是交給另一個執行緒做；之後的設定要等前面的都處理完才會回覆
            let _ = watcher.unwatch(&folder);
            let _ = watcher.configure(Config::default());
        }
    }
}

/// 結束登記並請頁籤重讀，讀取時會重新監看與登記。
fn resume(entry: Registered) {
    let letter = entry.letter;
    unregister(entry);
    let mut watched = lock(&WATCHED);
    for entry in watched.iter().filter(|w| w.letter == letter) {
        entry.dirty.store(true, Ordering::Relaxed);
    }
    watched.retain(|w| w.letter != letter);
    drop(watched);
    super::hook::repaint();
}

/// 過一陣子都沒有再問，就當成不退出了。
fn resume_later(notification: isize, asked: u32) {
    std::thread::spawn(move || {
        std::thread::sleep(RESUME_DELAY);
        let mut registered = lock(&REGISTERED);
        let found = registered
            .iter()
            .position(|r| r.notification == notification && r.asked == asked);
        if let Some(index) = found {
            let entry = registered.swap_remove(index);
            drop(registered);
            resume(entry);
        }
    });
}

/// 處理 `WM_DEVICECHANGE`。
pub(super) fn device_change(wparam: WPARAM, lparam: LPARAM) {
    if lparam.0 == 0 {
        return;
    }
    let event = wparam.0 as u32;
    let known = [
        DBT_CUSTOMEVENT,
        DBT_DEVICEQUERYREMOVE,
        DBT_DEVICEQUERYREMOVEFAILED,
        DBT_DEVICEREMOVECOMPLETE,
    ];
    if !known.contains(&event) {
        return;
    }
    // SAFETY: 這幾種事件的 lparam 指向以 `DEV_BROADCAST_HDR` 開頭的資料，處理期間有效
    let (notification, detail) = unsafe {
        let header = lparam.0 as *const DEV_BROADCAST_HDR;
        if (*header).dbch_devicetype != DBT_DEVTYP_HANDLE {
            return;
        }
        let data = lparam.0 as *const DEV_BROADCAST_HANDLE;
        // 只有自訂事件才有後面的代號
        let detail = (event == DBT_CUSTOMEVENT).then(|| (*data).dbch_eventguid);
        ((*data).dbch_hdevnotify.0 as isize, detail)
    };
    let mut registered = lock(&REGISTERED);
    let found = registered
        .iter()
        .position(|r| r.notification == notification);
    let Some(index) = found else {
        return;
    };
    let entry = &mut registered[index];
    if event == DBT_DEVICEQUERYREMOVE || detail == Some(GUID_IO_VOLUME_LOCK) {
        close_root(entry);
        entry.asked += 1;
        let letter = entry.letter;
        drop(registered);
        release(letter);
    } else if event == DBT_DEVICEQUERYREMOVEFAILED || detail == Some(GUID_IO_VOLUME_LOCK_FAILED) {
        resume_later(notification, entry.asked);
    } else if event == DBT_DEVICEREMOVECOMPLETE || detail == Some(GUID_IO_VOLUME_UNLOCK) {
        let entry = registered.swap_remove(index);
        drop(registered);
        resume(entry);
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::sync::mpsc::channel;
    use std::time::Instant;

    use notify::RecursiveMode;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Query_And_Remove_SubTreeW, CM_REMOVE_NO_RESTART, CR_SUCCESS, PNP_VETO_TYPE,
    };
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
        WINDOW_EX_STYLE, WINDOW_STYLE, WM_DEVICECHANGE,
    };
    use windows::core::w;

    use super::super::eject;
    use super::*;

    const LETTER: char = 'T';

    unsafe extern "system" fn subclass(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if message == WM_DEVICECHANGE {
            device_change(wparam, lparam);
        }
        unsafe { DefSubclassProc(window, message, wparam, lparam) }
    }

    /// 在另一個執行緒做事，同時處理視窗訊息，和 mfm 執行時一樣。
    fn pump<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = channel();
        std::thread::spawn(move || tx.send(work()));
        let limit = Instant::now() + Duration::from_secs(60);
        loop {
            if let Ok(result) = rx.try_recv() {
                return result;
            }
            assert!(Instant::now() < limit, "等太久");
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn diskpart(dir: &Path, script: &str) {
        let file = dir.join("diskpart.txt");
        std::fs::write(&file, script).unwrap();
        let output = Command::new("diskpart").arg("/s").arg(&file).output();
        let output = output.unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{text}");
    }

    fn watcher(folder: &Path) -> Arc<Slot> {
        let mut watcher = notify::recommended_watcher(|_| {}).unwrap();
        watcher.watch(folder, RecursiveMode::NonRecursive).unwrap();
        Arc::new(Mutex::new(Some(watcher)))
    }

    /// 虛擬硬碟不是可以退出的裝置，改用移除；系統詢問各個程式的方式相同。
    fn remove(device: u32) -> Result<(), String> {
        let mut veto = PNP_VETO_TYPE::default();
        let mut name = [0u16; 260];
        let result = unsafe {
            CM_Query_And_Remove_SubTreeW(
                device,
                Some(&mut veto),
                Some(&mut name),
                CM_REMOVE_NO_RESTART,
            )
        };
        if result == CR_SUCCESS {
            return Ok(());
        }
        Err(format!(
            "{result:?} {veto:?} {}",
            String::from_utf16_lossy(&name)
        ))
    }

    /// 用虛擬硬碟代替 USB 磁碟。需要系統管理員權限，只在 CI 執行。
    #[test]
    fn lets_go_of_a_disk_being_removed() {
        if std::env::var_os("CI").is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("mfm-removal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let disk = dir.join("disk.vhd");
        diskpart(
            &dir,
            &format!(
                "create vdisk file=\"{}\" maximum=64 type=expandable\nattach vdisk\n\
                 create partition primary\nformat fs=ntfs quick\nassign letter={LETTER}\n",
                disk.display()
            ),
        );
        let root = PathBuf::from(format!("{LETTER}:\\"));
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        assert!(unsafe { SetWindowSubclass(window, Some(subclass), 1, 0) }.as_bool());

        // 沒有登記時，監看會擋住磁碟
        let blocking = watcher(&root);
        assert!(pump(|| eject::lock_volume(LETTER).map(|_| ())).is_err());
        drop(blocking);

        let dirty = Arc::new(AtomicBool::new(false));
        let slot = watcher(&root);
        track(LETTER, &root, &slot, dirty.clone());
        register(window, LETTER);
        assert_eq!(lock(&REGISTERED).len(), 1);
        let locked = pump(|| eject::lock_volume(LETTER).map(|_| ()));
        assert_eq!(locked, Ok(()));
        assert!(lock(&slot).is_none());
        // 解除鎖定後恢復監看
        pump(|| std::thread::sleep(Duration::from_millis(500)));
        assert!(dirty.load(Ordering::Relaxed));
        assert!(lock(&REGISTERED).is_empty());

        dirty.store(false, Ordering::Relaxed);
        let slot = watcher(&root);
        track(LETTER, &root, &slot, dirty.clone());
        register(window, LETTER);
        let removed = pump(|| remove(eject::find_disk(LETTER).unwrap()));
        assert_eq!(removed, Ok(()));
        assert!(lock(&slot).is_none());
        assert!(!root.exists());

        let _ = unsafe { DestroyWindow(window) };
        diskpart(
            &dir,
            &format!("select vdisk file=\"{}\"\ndetach vdisk\n", disk.display()),
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
