//! 列出資源回收筒的內容，以及它的圖示。還原與清空在 `fileops`。

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_RecycleBinFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
    SHGSI_ICON, SHGSI_LARGEICON, SHGetKnownFolderItem, SHGetStockIconInfo, SHQUERYRBINFO,
    SHQueryRecycleBinW, SHSTOCKICONINFO, SIID_RECYCLER, SIID_RECYCLERFULL,
};
use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;
use windows::core::PCWSTR;

use super::fileops::path_of;
use super::{Pixels, icons, wide};
use crate::platform::trash::Trashed;

/// `GetDriveTypeW` 的回傳值：固定式磁碟。
const FIXED: u32 = 3;

/// 內容有變動時要重讀的資料夾：每個固定式磁碟上自己的回收筒。
pub fn trash_folders() -> Vec<PathBuf> {
    icons::drives()
        .into_iter()
        .filter(|drive| unsafe { GetDriveTypeW(PCWSTR(wide(drive).as_ptr())) } == FIXED)
        // 監看會擋住退出；外接硬碟的回收筒有變動時不會自動更新
        .filter(|drive| !super::can_eject(drive))
        .filter_map(|drive| std::fs::read_dir(drive.join("$Recycle.Bin")).ok())
        .flat_map(|users| users.flatten().map(|user| user.path()))
        // 其他使用者的讀不到
        .filter(|folder| std::fs::read_dir(folder).is_ok())
        .collect()
}

/// 所有磁碟的資源回收筒裡的項目。
pub fn trash_items() -> Result<Vec<Trashed>, String> {
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let items = list().map_err(|error| error.message());
        if com.is_ok() {
            CoUninitialize();
        }
        items
    }
}

/// 位置由系統列出（使用者的資料夾可能改放到別處），內容看 `$I…` 的紀錄。
fn list() -> windows::core::Result<Vec<Trashed>> {
    let mut found = Vec::new();
    unsafe {
        let bin: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = bin.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut next = [None];
            let mut count = 0;
            items.Next(&mut next, Some(&mut count))?;
            let [Some(item)] = next else {
                return Ok(found);
            };
            let Some(path) = path_of(&item) else {
                continue;
            };
            let info = info_path(&path).and_then(|info| std::fs::read(info).ok());
            let (from, deleted) = info.as_deref().and_then(parse_info).unzip();
            let name = from
                .as_deref()
                .and_then(Path::file_name)
                .or(path.file_name());
            found.push(Trashed {
                name: name.unwrap_or_default().to_string_lossy().into_owned(),
                bin: path,
                from,
                deleted,
            });
        }
    }
}

/// `$R…` 是內容，同名的 `$I…` 記著原本的位置。
pub(super) fn info_path(bin: &Path) -> Option<PathBuf> {
    let rest = bin.file_name()?.to_str()?.strip_prefix("$R")?;
    Some(bin.with_file_name(format!("$I{rest}")))
}

/// `$I…` 的內容：版本、大小、刪除時間各 8 個位元組，接著是原本的路徑。
/// 第 1 版（Windows 8.1 以前）的路徑固定 260 個字元，第 2 版前面有長度。
fn parse_info(data: &[u8]) -> Option<(PathBuf, SystemTime)> {
    let number = |at: usize| Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?));
    let path = match number(0)? {
        1 => data.get(24..)?,
        2 => data.get(28..)?,
        _ => return None,
    };
    let path = path.as_chunks::<2>().0.iter();
    let path = path.map(|&unit| u16::from_le_bytes(unit));
    let path: Vec<u16> = path.take_while(|&unit| unit != 0).collect();
    let path = PathBuf::from(OsString::from_wide(&path));
    // 從 1601 年起算，單位是 100 奈秒
    let since_1970 = number(16)?.checked_sub(116_444_736_000_000_000)?;
    let since_1970 = Duration::from_micros(since_1970 / 10);
    path.file_name()?;
    Some((path, SystemTime::UNIX_EPOCH + since_1970))
}

pub fn trash_has_items() -> bool {
    let mut info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.is_ok() && info.i64NumItems > 0
}

pub fn trash_icon(full: bool) -> Option<Pixels> {
    let mut info = SHSTOCKICONINFO {
        cbSize: size_of::<SHSTOCKICONINFO>() as u32,
        ..Default::default()
    };
    let icon = if full {
        SIID_RECYCLERFULL
    } else {
        SIID_RECYCLER
    };
    unsafe {
        SHGetStockIconInfo(icon, SHGSI_ICON | SHGSI_LARGEICON, &mut info).ok()?;
        let pixels = icons::hicon_to_rgba(info.hIcon);
        let _ = DestroyIcon(info.hIcon);
        pixels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_record_versions() {
        let path = r"C:\資料\a.txt";
        let wide: Vec<u8> = path
            .encode_utf16()
            .chain(Some(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        let time = 116_444_736_000_000_000u64 + 10_000_000;
        for version in [1u64, 2] {
            let mut data = Vec::new();
            for number in [version, 5, time] {
                data.extend(number.to_le_bytes());
            }
            if version == 2 {
                data.extend((path.encode_utf16().count() as u32 + 1).to_le_bytes());
            }
            data.extend(&wide);
            let (from, deleted) = parse_info(&data).unwrap();
            assert_eq!(from, Path::new(path));
            assert_eq!(deleted, SystemTime::UNIX_EPOCH + Duration::from_secs(1));
            assert!(parse_info(&data[..20]).is_none());
        }
    }

    #[test]
    fn icons_have_content() {
        for full in [false, true] {
            let (width, height, pixels) = trash_icon(full).unwrap();
            assert_eq!(pixels.len(), width * height * 4);
            assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[3] != 0));
        }
    }
}
