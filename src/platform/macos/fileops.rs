//! macOS 的垃圾桶、壓縮與新增資料夾；共用的檔案操作在 `platform/fileops.rs`。

use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFeatureUnsupportedError, NSFileManager};

use super::super::fileops::{spawn, with_progress};
use super::{dialogs, file_url, transfer as engine};
use crate::i18n::t;

type Done = Box<dyn FnOnce() + Send>;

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

/// 壓縮選取的項目，壓縮檔放在同一個資料夾。
pub(super) fn compress(paths: Vec<PathBuf>, done: Done) {
    let work = move || {
        let result = with_progress("正在壓縮", |p| super::compress::compress(&paths, p));
        if let Err(error) = result {
            dialogs::message(t("無法壓縮").to_owned(), error.to_string());
        }
    };
    spawn(work, done);
}

/// 在資料夾裡建立「新增資料夾」，名稱重複時加上編號。
pub(super) fn new_folder(parents: Vec<PathBuf>, done: Done) {
    let work = move || {
        for parent in parents {
            let mut target = parent.join(t("新增資料夾"));
            if target.symlink_metadata().is_ok() {
                target = engine::unique(&target, true, false);
            }
            if let Err(error) = std::fs::create_dir(&target) {
                let title = t("無法新增資料夾").to_owned();
                dialogs::message(title, error.to_string());
            }
        }
    };
    spawn(work, done);
}
