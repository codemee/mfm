//! macOS 的垃圾桶；共用的檔案操作在 `platform/fileops.rs`。

use std::io::{Error, ErrorKind, Result};
use std::path::Path;

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFeatureUnsupportedError, NSFileManager};

use super::file_url;

/// 背景執行緒沒有自動釋放池，要自己準備。
pub fn with_pool(work: impl FnOnce()) {
    autoreleasepool(|_| work());
}

/// 移到垃圾桶；磁碟沒有垃圾桶時錯誤種類為 `Unsupported`。
pub fn trash(path: &Path) -> Result<()> {
    let url = file_url(path).ok_or(ErrorKind::InvalidInput)?;
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|error| {
            let kind = if error.code() == NSFeatureUnsupportedError {
                ErrorKind::Unsupported
            } else {
                ErrorKind::Other
            };
            Error::new(kind, error.localizedDescription().to_string())
        })
}
