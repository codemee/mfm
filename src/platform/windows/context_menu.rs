//! 系統 Shell 右鍵功能表。
//!
//! `TrackPopupMenuEx` 是 modal 迴圈，不能在 egui 的事件處理中呼叫；第三方擴充功能也可能卡住。
//! 因此整個功能表跑在專屬的 STA 執行緒上，由一個隱藏視窗當擁有者。

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::IBindCtx;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, CMF_CANRENAME, CMF_EXPLORE, CMF_EXTENDEDVERBS, CMF_NORMAL,
    CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, GCS_VERBW, IContextMenu, IContextMenu2,
    IContextMenu3, IShellFolder, SHBindToObject, SHBindToParent, SHCreateShellItemArrayFromIDLists,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW, GetCursorPos,
    GetForegroundWindow, GetMessageW, HMENU, MSG, PostMessageW, RegisterClassW, SW_SHOWNORMAL,
    SetForegroundWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage,
    WM_APP, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_NULL, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{Interface, PCSTR, PCWSTR, PSTR, Result, w};

use super::pidl::Pidl;
use super::wide;
use crate::platform::MenuTarget;

const WM_SHOW_MENU: u32 = WM_APP + 1;
const FIRST_ID: u32 = 1;
const LAST_ID: u32 = 0x7FFF;
const CMIC_MASK_UNICODE: u32 = 0x4000;
const CMIC_MASK_PTINVOKE: u32 = 0x2000_0000;

/// 功能表結束時呼叫；參數為 `true` 表示使用者選了「重新命名」，由清單自己處理。
type Done = Box<dyn FnOnce(bool) + Send>;

struct Request {
    target: MenuTarget,
    extended: bool,
    at: POINT,
    /// 發出要求時的主視窗，功能表關閉後把焦點還給它。
    origin: isize,
    done: Done,
}

thread_local! {
    /// 顯示中的功能表；子功能表與自繪項目的訊息要轉送給它。
    static ACTIVE: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

pub struct ContextMenu {
    window: isize,
}

impl ContextMenu {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || unsafe {
            // 剪貼簿與拖放相關的功能表項目需要 OLE
            let _ = OleInitialize(None);
            let Ok(window) = create_owner_window() else {
                let _ = tx.send(0);
                return;
            };
            let _ = tx.send(window.0 as isize);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
        Self {
            window: rx.recv().unwrap_or(0),
        }
    }

    /// 在滑鼠游標處顯示功能表。`done` 於功能表結束後在背景執行緒呼叫。
    pub fn show(&self, target: MenuTarget, extended: bool, done: Done) {
        let mut at = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut at);
        }
        let request = Box::into_raw(Box::new(Request {
            target,
            extended,
            at,
            origin: unsafe { GetForegroundWindow() }.0 as isize,
            done,
        }));
        let posted = self.window != 0
            && unsafe {
                PostMessageW(
                    Some(HWND(self.window as *mut _)),
                    WM_SHOW_MENU,
                    WPARAM(0),
                    LPARAM(request as isize),
                )
            }
            .is_ok();
        if !posted {
            // SAFETY: 訊息沒有送出，所有權仍在這裡。
            drop(unsafe { Box::from_raw(request) });
        }
    }
}

unsafe fn create_owner_window() -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance.into(),
            lpszClassName: w!("mfm.ContextMenuOwner"),
            ..Default::default()
        };
        RegisterClassW(&class);
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.lpszClassName,
            w!("mfm"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_SHOW_MENU => {
            // SAFETY: lparam 是 `show` 交出所有權的 Box<Request>。
            let request = unsafe { Box::from_raw(lparam.0 as *mut Request) };
            // 功能表開啟時的 modal 迴圈仍會派送訊息，避免重入
            if !BUSY.replace(true) {
                let Request {
                    target,
                    extended,
                    at,
                    origin,
                    done,
                } = *request;
                let rename =
                    unsafe { track(window, &target, extended, at, HWND(origin as *mut _)) }
                        .unwrap_or(false);
                ACTIVE.set(None);
                BUSY.set(false);
                done(rename);
            }
            LRESULT(0)
        }
        WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR => {
            let active = ACTIVE.with_borrow(Clone::clone);
            if let Some(menu) = active {
                if let Ok(menu3) = menu.cast::<IContextMenu3>() {
                    let mut result = LRESULT(0);
                    if unsafe { menu3.HandleMenuMsg2(message, wparam, lparam, Some(&mut result)) }
                        .is_ok()
                    {
                        return result;
                    }
                } else if let Ok(menu2) = menu.cast::<IContextMenu2>()
                    && unsafe { menu2.HandleMenuMsg(message, wparam, lparam) }.is_ok()
                {
                    return LRESULT(0);
                }
            }
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// 取得目標對應的 `IContextMenu`，以及指令執行時的工作資料夾。
unsafe fn context_menu_for(window: HWND, target: &MenuTarget) -> Result<(IContextMenu, PathBuf)> {
    unsafe {
        match target {
            MenuTarget::Background(folder) => {
                let pidl = Pidl::parse(folder)?;
                let shell: IShellFolder =
                    SHBindToObject(None::<&IShellFolder>, pidl.0, None::<&IBindCtx>)?;
                Ok((shell.CreateViewObject(window)?, folder.clone()))
            }
            MenuTarget::Items(paths) => {
                let pidls = paths
                    .iter()
                    .map(|p| Pidl::parse(p))
                    .collect::<Result<Vec<_>>>()?;
                let folder = paths
                    .first()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                // 搜尋結果可能來自不同的資料夾；`GetUIObjectOf` 的項目必須在同一個資料夾，
                // 混用會對到第一個資料夾裡的同名檔案
                if paths.iter().any(|p| p.parent() != Some(folder.as_path())) {
                    let ids: Vec<*const ITEMIDLIST> =
                        pidls.iter().map(|p| p.0.cast_const()).collect();
                    let items = SHCreateShellItemArrayFromIDLists(&ids)?;
                    let menu = items.BindToHandler(None::<&IBindCtx>, &BHID_SFUIObject)?;
                    return Ok((menu, folder));
                }
                let mut parent: Option<IShellFolder> = None;
                let mut children: Vec<*const ITEMIDLIST> = Vec::new();
                for pidl in &pidls {
                    // child 指向 pidl 內部，不需另外釋放
                    let mut child = std::ptr::null_mut();
                    let folder: IShellFolder = SHBindToParent(pidl.0, Some(&mut child))?;
                    parent.get_or_insert(folder);
                    children.push(child);
                }
                let parent = parent.ok_or_else(windows::core::Error::empty)?;
                let menu = parent.GetUIObjectOf(window, &children, None)?;
                Ok((menu, folder))
            }
        }
    }
}

unsafe fn fill(menu: &IContextMenu, popup: HMENU, extended: bool, rename: bool) -> Result<()> {
    let mut flags = CMF_NORMAL | CMF_EXPLORE;
    if rename {
        flags |= CMF_CANRENAME;
    }
    if extended {
        flags |= CMF_EXTENDEDVERBS;
    }
    unsafe {
        menu.QueryContextMenu(popup, 0, FIRST_ID, LAST_ID, flags)
            .ok()
    }
}

unsafe fn track(
    window: HWND,
    target: &MenuTarget,
    extended: bool,
    at: POINT,
    origin: HWND,
) -> Result<bool> {
    unsafe {
        let (menu, folder) = context_menu_for(window, target)?;
        let popup = CreatePopupMenu()?;
        let result = (|| {
            // 只有單一項目能在清單內重新命名
            let single = matches!(target, MenuTarget::Items(paths) if paths.len() == 1);
            fill(&menu, popup, extended, single)?;
            ACTIVE.set(Some(menu.clone()));
            // 擁有者不在前景時，點功能表外面不會關閉它
            let _ = SetForegroundWindow(window);
            let id = TrackPopupMenuEx(
                popup,
                (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                at.x,
                at.y,
                window,
                None,
            )
            .0 as u32;
            let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
            if id >= FIRST_ID {
                if is_rename(&menu, id - FIRST_ID) {
                    return Ok(true);
                }
                invoke(&menu, window, id - FIRST_ID, &folder, at)?;
            }
            Ok(false)
        })();
        let _ = DestroyMenu(popup);
        // 指令若開了自己的視窗（例如「內容」），不要搶走它的焦點
        if GetForegroundWindow() == window {
            let _ = SetForegroundWindow(origin);
        }
        result
    }
}

/// 選到的指令是否為「重新命名」。它需要檢視元件配合，不能直接執行。
unsafe fn is_rename(menu: &IContextMenu, offset: u32) -> bool {
    unsafe { verb(menu, offset) }.as_deref() == Some("rename")
}

/// 指令的內部名稱，不隨系統語言改變。
unsafe fn verb(menu: &IContextMenu, offset: u32) -> Option<String> {
    let mut verb = [0u16; 64];
    let found = unsafe {
        menu.GetCommandString(
            offset as usize,
            GCS_VERBW,
            None,
            PSTR(verb.as_mut_ptr().cast()),
            verb.len() as u32,
        )
    };
    found.ok()?;
    let length = verb.iter().position(|&c| c == 0).unwrap_or(verb.len());
    Some(String::from_utf16_lossy(&verb[..length]))
}

unsafe fn invoke(
    menu: &IContextMenu,
    window: HWND,
    offset: u32,
    folder: &Path,
    at: POINT,
) -> Result<()> {
    let directory = wide(folder);
    let verb = offset as usize as *const u8;
    let info = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE,
        hwnd: window,
        lpVerb: PCSTR(verb),
        lpVerbW: PCWSTR(verb.cast()),
        lpDirectoryW: PCWSTR(directory.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ptInvoke: at,
        ..Default::default()
    };
    unsafe { menu.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO) }
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{GetMenuItemCount, GetMenuItemID};

    use super::*;

    /// 不顯示功能表，只確認能為檔案、多選與資料夾空白處建立出項目。
    #[test]
    fn builds_menus() {
        let dir = std::env::temp_dir().join(format!("mfm-menu-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.txt");
        let b = dir.join("中文 b.txt");
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        unsafe {
            let _ = OleInitialize(None);
            let window = create_owner_window().unwrap();
            for target in [
                MenuTarget::Items(vec![a.clone()]),
                MenuTarget::Items(vec![a, b]),
                MenuTarget::Background(dir.clone()),
            ] {
                let (menu, _) = context_menu_for(window, &target).unwrap();
                let popup = CreatePopupMenu().unwrap();
                fill(&menu, popup, false, false).unwrap();
                assert!(GetMenuItemCount(Some(popup)) > 2);
                DestroyMenu(popup).unwrap();
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 搜尋結果來自不同的資料夾時，指令要作用在選取的檔案，而不是第一個資料夾裡的同名檔案。
    #[test]
    fn menu_commands_reach_items_in_different_folders() {
        let dir = std::env::temp_dir().join(format!("mfm-menu-apart-{}", std::process::id()));
        let (one, two) = (dir.join("one"), dir.join("two"));
        for folder in [&one, &two] {
            std::fs::create_dir_all(folder).unwrap();
            for name in ["a.txt", "b.txt"] {
                std::fs::write(folder.join(name), name).unwrap();
            }
        }
        let paths = vec![one.join("a.txt"), two.join("b.txt")];
        unsafe {
            let _ = OleInitialize(None);
            let window = create_owner_window().unwrap();
            let (menu, folder) =
                context_menu_for(window, &MenuTarget::Items(paths.clone())).unwrap();
            let popup = CreatePopupMenu().unwrap();
            fill(&menu, popup, false, false).unwrap();
            assert!(GetMenuItemCount(Some(popup)) > 2);
            let copy = (0..GetMenuItemCount(Some(popup)))
                .map(|i| GetMenuItemID(popup, i))
                .filter(|id| (FIRST_ID..=LAST_ID).contains(id))
                .find(|id| verb(&menu, id - FIRST_ID).as_deref() == Some("copy"))
                .expect("功能表要有「複製」");
            invoke(&menu, window, copy - FIRST_ID, &folder, POINT::default()).unwrap();
            DestroyMenu(popup).unwrap();
            let (mut copied, _) = crate::platform::clipboard_get().unwrap();
            copied.sort();
            // 暫存資料夾可能是 8.3 短檔名，比較前先統一
            let real = |p: &PathBuf| p.canonicalize().unwrap();
            assert_eq!(
                copied.iter().map(real).collect::<Vec<_>>(),
                paths.iter().map(real).collect::<Vec<_>>()
            );
            crate::platform::clipboard_clear();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
