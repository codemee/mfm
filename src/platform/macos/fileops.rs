//! macOS 的垃圾桶；共用的檔案操作在 `platform/fileops.rs`。

use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFeatureUnsupportedError, NSFileManager};

use super::file_url;

/// 背景執行緒沒有自動釋放池，要自己準備。
pub fn with_pool(work: impl FnOnce()) {
    autoreleasepool(|_| work());
}

/// 移到垃圾桶，回傳在垃圾桶裡的位置；磁碟沒有垃圾桶時錯誤種類為 `Unsupported`。
pub fn trash(path: &Path) -> Result<PathBuf> {
    let url = file_url(path).ok_or(ErrorKind::InvalidInput)?;
    let mut trashed = None;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, Some(&mut trashed))
        .map_err(|error| {
            let kind = if error.code() == NSFeatureUnsupportedError {
                ErrorKind::Unsupported
            } else {
                ErrorKind::Other
            };
            Error::new(kind, error.localizedDescription().to_string())
        })?;
    // 沒有回報位置時給空路徑：檔案已經丟掉了，只是不能復原
    Ok(trashed
        .and_then(|url| url.to_file_path())
        .unwrap_or_default())
}

/// 項目從垃圾桶放回去之後的整理；Finder 自己會更新。
pub fn untrashed(_bin: &Path) {}
