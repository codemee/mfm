//! 檔案總管「快速存取」裡的資料夾（釘選與常用），順序與檔案總管相同。

use std::path::PathBuf;

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx,
};
use windows::Win32::System::SystemServices::{SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{Result, w};

fn folders() -> Result<Vec<PathBuf>> {
    let home: IShellItem = unsafe {
        SHCreateItemFromParsingName(
            w!("shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}"),
            None::<&IBindCtx>,
        )?
    };
    let items: IEnumShellItems = unsafe { home.BindToHandler(None::<&IBindCtx>, &BHID_EnumItems)? };
    let mut out = Vec::new();
    loop {
        let mut next = [None];
        let mut fetched = 0;
        unsafe { items.Next(&mut next, Some(&mut fetched))? };
        let Some(item) = next[0].take().filter(|_| fetched == 1) else {
            break;
        };
        // 清單裡也有最近使用的檔案；壓縮檔同時帶有資料夾與檔案屬性
        let Ok(attributes) = (unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM) }) else {
            continue;
        };
        if attributes.0 & SFGAO_FOLDER.0 == 0 || attributes.0 & SFGAO_STREAM.0 != 0 {
            continue;
        }
        // 資源回收筒等虛擬資料夾沒有路徑，略過
        if let Ok(name) = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) } {
            if let Ok(path) = unsafe { name.to_string() } {
                out.push(PathBuf::from(path));
            }
            unsafe { CoTaskMemFree(Some(name.0.cast_const().cast())) };
        }
    }
    Ok(out)
}

/// 可能因網路位置而耗時，只能在背景執行緒呼叫。
pub fn quick_access() -> Vec<PathBuf> {
    unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let out = folders().unwrap_or_default();
        if com.is_ok() {
            CoUninitialize();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_quick_access() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let found = folders().unwrap();
        assert!(found.iter().all(|p| !p.as_os_str().is_empty()));
    }
}
