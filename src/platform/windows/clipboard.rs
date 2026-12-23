//! 檔案剪貼簿（`CF_HDROP` + `Preferred DropEffect`），與檔案總管互通。

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND, POINT};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_HDROP;
use windows::Win32::UI::Shell::{DROPFILES, DragQueryFileW, HDROP};
use windows::core::{BOOL, w};

const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;
const DROPEFFECT_LINK: u32 = 4;

/// 開啟期間獨占剪貼簿，離開範圍時關閉。
struct Clipboard;

impl Clipboard {
    fn open() -> Option<Self> {
        // 其他程式可能正好占用著，稍等重試
        for _ in 0..5 {
            if unsafe { OpenClipboard(Some(super::main_window())) }.is_ok() {
                return Some(Self);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        None
    }

    fn set(&self, format: u32, bytes: &[u8]) -> bool {
        unsafe {
            let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else {
                return false;
            };
            let target = GlobalLock(memory).cast::<u8>();
            if !target.is_null() {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len());
                let _ = GlobalUnlock(memory);
                // 成功後記憶體歸系統所有
                if SetClipboardData(format, Some(HANDLE(memory.0))).is_ok() {
                    return true;
                }
            }
            let _ = GlobalFree(Some(memory));
            false
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn effect_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
}

/// `DROPFILES` 表頭後面接以 NUL 分隔、雙 NUL 結尾的 UTF-16 路徑。
fn drop_files(paths: &[PathBuf]) -> Vec<u8> {
    let header = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        pt: POINT::default(),
        fNC: BOOL(0),
        fWide: BOOL(1),
    };
    // SAFETY: DROPFILES 是沒有填充位元組要求的純資料結構
    let mut bytes = unsafe {
        std::slice::from_raw_parts((&raw const header).cast::<u8>(), size_of::<DROPFILES>())
    }
    .to_vec();
    for path in paths {
        for unit in path.as_os_str().encode_wide().chain(Some(0)) {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

pub fn clipboard_set(paths: &[PathBuf], cut: bool) -> bool {
    if paths.is_empty() {
        return false;
    }
    let Some(clipboard) = Clipboard::open() else {
        return false;
    };
    if unsafe { EmptyClipboard() }.is_err() {
        return false;
    }
    let effect = if cut {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY | DROPEFFECT_LINK
    };
    clipboard.set(u32::from(CF_HDROP.0), &drop_files(paths))
        && clipboard.set(effect_format(), &effect.to_le_bytes())
}

/// `HDROP` 裡的檔案路徑。
///
/// # Safety
/// `drop` 必須是有效的 `HDROP`。
pub(super) unsafe fn paths_of(drop: HDROP) -> Vec<PathBuf> {
    unsafe {
        let count = DragQueryFileW(drop, u32::MAX, None);
        (0..count)
            .map(|i| {
                let mut name = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                let length = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                PathBuf::from(OsString::from_wide(&name[..length]))
            })
            .collect()
    }
}

/// 剪貼簿裡的檔案，以及是否為「剪下」。
pub fn clipboard_get() -> Option<(Vec<PathBuf>, bool)> {
    let _clipboard = Clipboard::open()?;
    unsafe {
        let drop = HDROP(GetClipboardData(u32::from(CF_HDROP.0)).ok()?.0);
        let paths = paths_of(drop);
        let cut = GetClipboardData(effect_format())
            .ok()
            .is_some_and(|handle| {
                let memory = windows::Win32::Foundation::HGLOBAL(handle.0);
                let value = GlobalLock(memory).cast::<u32>();
                if value.is_null() {
                    return false;
                }
                let effect = value.read_unaligned();
                let _ = GlobalUnlock(memory);
                effect & DROPEFFECT_MOVE != 0
            });
        Some((paths, cut))
    }
}

/// 「剪下」中的檔案。
pub fn clipboard_cut() -> Vec<PathBuf> {
    match clipboard_get() {
        Some((paths, true)) => paths,
        _ => Vec::new(),
    }
}

pub fn clipboard_clear() {
    if let Some(_clipboard) = Clipboard::open() {
        unsafe {
            let _ = EmptyClipboard();
        }
    }
}

/// 剪貼簿內容每次變動都會遞增。
pub fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

/// 尚未呼叫 `init` 時用的空視窗代碼。
pub(super) const NO_WINDOW: HWND = HWND(std::ptr::null_mut());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_files_layout() {
        let bytes = drop_files(&[PathBuf::from("a"), PathBuf::from("中")]);
        let header = size_of::<DROPFILES>();
        assert_eq!(bytes[0] as usize, header);
        let units: Vec<u16> = bytes[header..]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(units, [u16::from(b'a'), 0, '中' as u16, 0, 0]);
    }
}
