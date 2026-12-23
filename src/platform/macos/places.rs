//! 掛載的磁碟，以及 Finder 側邊欄「個人收藏」裡的資料夾。

use std::path::PathBuf;

use objc2::Message;
use objc2::rc::{Retained, autoreleasepool};
use objc2_core_foundation::{CFArray, CFRetained, CFURL};
use objc2_foundation::{
    NSFileManager, NSNumber, NSURL, NSURLVolumeIsBrowsableKey, NSVolumeEnumerationOptions,
};

/// 使用者看得到的磁碟；系統自己掛載的不列出。
pub fn drives() -> Vec<PathBuf> {
    autoreleasepool(|_| {
        let volumes = NSFileManager::defaultManager()
            .mountedVolumeURLsIncludingResourceValuesForKeys_options(
                None,
                NSVolumeEnumerationOptions::SkipHiddenVolumes,
            );
        let mut paths: Vec<PathBuf> = volumes
            .iter()
            .flat_map(|urls| urls.iter())
            .filter(|url| browsable(url))
            .filter_map(|url| url.to_file_path())
            .collect();
        if paths.is_empty() {
            paths.push("/".into());
        }
        paths
    })
}

fn browsable(url: &NSURL) -> bool {
    let mut value = None;
    // SAFETY: `NSURLVolumeIsBrowsableKey` 的值是 NSNumber
    let found = unsafe { url.getResourceValue_forKey_error(&mut value, NSURLVolumeIsBrowsableKey) };
    found.is_err()
        || value
            .and_then(|v| v.downcast::<NSNumber>().ok())
            .is_none_or(|v| v.boolValue())
}

/// Finder 側邊欄的資料夾，順序相同。
///
/// 系統沒有提供替代的公開介面；這組函式雖然標示為過時，目前仍能讀取。
/// 哪天讀不到時，這一區會是空的，不影響其他功能。
#[allow(deprecated)]
pub fn quick_access() -> Vec<PathBuf> {
    use objc2_core_services::{
        LSSharedFileList, LSSharedFileListItem, kLSSharedFileListDoNotMountVolumes,
        kLSSharedFileListFavoriteItems, kLSSharedFileListNoUserInteraction,
    };
    autoreleasepool(|_| {
        // SAFETY: 參數為系統提供的常數；快照裡都是 LSSharedFileListItem
        let items: CFRetained<CFArray<LSSharedFileListItem>> = unsafe {
            let Some(list) = LSSharedFileList::new(None, kLSSharedFileListFavoriteItems, None)
            else {
                return Vec::new();
            };
            let Some(items) = list.snapshot(std::ptr::null_mut()) else {
                return Vec::new();
            };
            CFRetained::cast_unchecked(items)
        };
        // 不為了列清單去連線或掛載網路磁碟
        let flags = kLSSharedFileListNoUserInteraction | kLSSharedFileListDoNotMountVolumes;
        items
            .iter()
            .filter_map(|item| {
                let url = unsafe { item.resolved_url(flags, std::ptr::null_mut()) }?;
                let url: &CFURL = &url;
                let url: Retained<NSURL> = AsRef::<NSURL>::as_ref(url).retain();
                // 「最近項目」等搜尋結果不是真正的資料夾；AirDrop 沒有路徑
                let path = url.to_file_path().filter(|_| url.hasDirectoryPath())?;
                let search = path
                    .extension()
                    .is_some_and(|e| e == "cannedSearch" || e == "savedSearch");
                (!search && !super::is_package(&path)).then_some(path)
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_the_startup_disk() {
        assert!(drives().contains(&PathBuf::from("/")));
    }

    #[test]
    fn reads_finder_sidebar() {
        assert!(quick_access().iter().all(|p| p.is_absolute()));
    }
}
