//! macOS 的垃圾桶：移入與列出內容；共用的檔案操作在 `platform/fileops.rs`。

use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use objc2::rc::autoreleasepool;
use objc2_foundation::{
    NSDate, NSFeatureUnsupportedError, NSFileManager, NSURLAddedToDirectoryDateKey,
};

use super::{drives, file_url};
use crate::i18n::t;
use crate::platform::trash::Trashed;
use crate::platform::{ds_store, undo};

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

/// 各磁碟的垃圾桶，以及磁碟的最上層；使用者自己的在最前面。
fn bins() -> Vec<(PathBuf, PathBuf)> {
    let home = directories::BaseDirs::new()
        .map(|dirs| (dirs.home_dir().join(".Trash"), PathBuf::from("/")));
    // SAFETY: 沒有參數，一定成功
    let user = unsafe { libc::getuid() }.to_string();
    let others = drives()
        .into_iter()
        .filter(|top| top != Path::new("/"))
        .map(|top| (top.join(".Trashes").join(&user), top))
        .filter(|(bin, _)| bin.is_dir());
    home.into_iter().chain(others).collect()
}

/// 內容有變動時要重讀的資料夾。
pub fn trash_folders() -> Vec<PathBuf> {
    bins().into_iter().map(|(bin, _)| bin).collect()
}

/// 所有磁碟的垃圾桶裡的項目。
pub fn trash_items() -> std::result::Result<Vec<Trashed>, String> {
    autoreleasepool(|_| {
        let mut items = Vec::new();
        for (i, (bin, top)) in bins().into_iter().enumerate() {
            match list(&bin, &top) {
                Ok(found) => items.extend(found),
                Err(error) if i > 0 || error.kind() == ErrorKind::NotFound => {}
                Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                    return Err(t("macOS 不允許 mfm 讀取垃圾桶。請到「系統設定 → 隱私權與安全性 → 完整磁碟取用權限」加入 mfm，再重新開啟 mfm。").to_owned());
                }
                Err(error) => return Err(error.to_string()),
            }
        }
        Ok(items)
    })
}

pub fn trash_has_items() -> bool {
    trash_folders().iter().any(|bin| {
        // 沒有權限時看不到內容，當成有東西
        std::fs::read_dir(bin).map_or_else(
            |error| error.kind() == ErrorKind::PermissionDenied,
            |items| items.flatten().any(|i| i.file_name() != ".DS_Store"),
        )
    })
}

/// 開啟「完整磁碟取用權限」設定的網址。
pub fn trash_permission_url() -> Option<&'static str> {
    Some("x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
}

fn list(bin: &Path, top: &Path) -> Result<Vec<Trashed>> {
    let items = std::fs::read_dir(bin)?;
    let records = std::fs::read(bin.join(".DS_Store")).unwrap_or_default();
    let records = ds_store::put_back(&records);
    // Finder 過一陣子才寫入檔案；剛才在 mfm 裡丟的可以查自己的紀錄
    let recent = undo::trashed();
    let mut found = Vec::new();
    for item in items {
        let item = item?;
        let file = item.file_name().to_string_lossy().into_owned();
        if file == ".DS_Store" {
            continue;
        }
        let path = item.path();
        let from = recent.get(&path).cloned().or_else(|| {
            let record = records.get(&file).filter(|r| !r.folder.is_empty())?;
            let name = if record.name.is_empty() {
                &file
            } else {
                &record.name
            };
            Some(top.join(record.folder.trim_start_matches('/')).join(name))
        });
        let name = from
            .as_deref()
            .and_then(Path::file_name)
            .map_or(file, |n| n.to_string_lossy().into_owned());
        found.push(Trashed {
            name,
            from,
            deleted: added(&path),
            bin: path,
        });
    }
    Ok(found)
}

/// 放進目前資料夾的時間，在垃圾桶裡就是丟掉的時間。
fn added(path: &Path) -> Option<SystemTime> {
    let mut value = None;
    // SAFETY: `NSURLAddedToDirectoryDateKey` 的值是 NSDate
    unsafe {
        file_url(path)?.getResourceValue_forKey_error(&mut value, NSURLAddedToDirectoryDateKey)
    }
    .ok()?;
    let seconds = value?.downcast::<NSDate>().ok()?.timeIntervalSince1970();
    SystemTime::UNIX_EPOCH.checked_add(Duration::try_from_secs_f64(seconds).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_items_with_their_origin() {
        let dir = std::env::temp_dir().join(format!("mfm-bin-{}", std::process::id()));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let sample = include_bytes!("../testdata/trash.DS_Store");
        std::fs::write(bin.join(".DS_Store"), sample).unwrap();
        for name in ["報告 10-20-30.txt", "不明.txt"] {
            std::fs::write(bin.join(name), "a").unwrap();
        }
        let mut items = list(&bin, Path::new("/")).unwrap();
        items.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(items.len(), 2);
        assert_eq!((&*items[0].name, &items[0].from), ("不明.txt", &None));
        assert_eq!(items[1].name, "報告.txt");
        assert_eq!(items[1].from, Some("/Users/me/文件/報告.txt".into()));
        let age = items[1].deleted.unwrap().elapsed().unwrap_or_default();
        assert!(age < Duration::from_secs(60));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
