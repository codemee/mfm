//! 系統檔案圖示。只依副檔名查詢（不讀取檔案本身），可以安全地在介面執行緒呼叫。

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, ReleaseDC,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, GetLogicalDrives,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{
    SHFILEINFOW, SHGFI_DISPLAYNAME, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES,
    SHGetFileInfoW,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::PCWSTR;

type Rgba = (usize, usize, Vec<u8>);

pub fn file_icon(path: &Path, is_dir: bool) -> Option<Rgba> {
    let name = if is_dir {
        "folder".to_owned()
    } else {
        match path.extension() {
            Some(e) => format!("file.{}", e.to_string_lossy()),
            None => "file".to_owned(),
        }
    };
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let mut info = SHFILEINFOW::default();
    unsafe {
        let found = SHGetFileInfoW(
            PCWSTR(name.as_ptr()),
            if is_dir {
                FILE_ATTRIBUTE_DIRECTORY
            } else {
                FILE_ATTRIBUTE_NORMAL
            },
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
        );
        if found == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let out = hicon_to_rgba(info.hIcon);
        let _ = DestroyIcon(info.hIcon);
        out
    }
}

/// 系統顯示名稱（例如「下載」、「本機磁碟 (C:)」）與專屬圖示。
/// 會實際存取該路徑，網路磁碟可能很慢，只能在背景執行緒呼叫。
pub fn shell_info(path: &Path) -> Option<(String, Option<Rgba>)> {
    let name = super::wide(path);
    let mut info = SHFILEINFOW::default();
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let found = SHGetFileInfoW(
            PCWSTR(name.as_ptr()),
            Default::default(),
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_DISPLAYNAME | SHGFI_ICON | SHGFI_LARGEICON,
        );
        let mut out = None;
        if found != 0 {
            let length = info.szDisplayName.iter().position(|&c| c == 0).unwrap_or(0);
            let label = String::from_utf16_lossy(&info.szDisplayName[..length]);
            let mut icon = None;
            if !info.hIcon.is_invalid() {
                icon = hicon_to_rgba(info.hIcon);
                let _ = DestroyIcon(info.hIcon);
            }
            if !label.is_empty() {
                out = Some((label, icon));
            }
        }
        if com.is_ok() {
            CoUninitialize();
        }
        out
    }
}

/// 目前掛載的磁碟根目錄。沒有插卡的讀卡機插槽也有代號，不列出。
pub fn drives() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| char::from(b'A' + i))
        .filter(|&letter| !super::eject::is_empty(letter))
        .map(|letter| PathBuf::from(format!("{letter}:\\")))
        .collect()
}

pub(super) fn hicon_to_rgba(icon: HICON) -> Option<Rgba> {
    unsafe {
        let mut ii = ICONINFO::default();
        GetIconInfo(icon, &mut ii).ok()?;
        let result = (|| {
            if ii.hbmColor.is_invalid() {
                return None;
            }
            let mut bm = BITMAP::default();
            let got = GetObjectW(
                ii.hbmColor.into(),
                size_of::<BITMAP>() as i32,
                Some(&mut bm as *mut _ as *mut c_void),
            );
            if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
                return None;
            }
            let (w, h) = (bm.bmWidth as usize, bm.bmHeight as usize);
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // 由上而下
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let dc = GetDC(None);
            let mut color = vec![0u8; w * h * 4];
            let lines = GetDIBits(
                dc,
                ii.hbmColor,
                0,
                h as u32,
                Some(color.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            // 沒有 alpha 的舊式圖示改用遮罩
            let has_alpha = color.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
            let mut mask = vec![0u8; w * h * 4];
            let mask_ok = !has_alpha
                && !ii.hbmMask.is_invalid()
                && GetDIBits(
                    dc,
                    ii.hbmMask,
                    0,
                    h as u32,
                    Some(mask.as_mut_ptr().cast()),
                    &mut bmi,
                    DIB_RGB_COLORS,
                ) != 0;
            ReleaseDC(None, dc);
            if lines == 0 {
                return None;
            }
            for (i, p) in color.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                p.swap(0, 2); // BGRA -> RGBA
                if !has_alpha {
                    p[3] = if mask_ok && mask[i * 4] != 0 { 0 } else { 255 };
                }
            }
            Some((w, h, color))
        })();
        let _ = DeleteObject(ii.hbmColor.into());
        let _ = DeleteObject(ii.hbmMask.into());
        result
    }
}
