//! 移到垃圾桶、永久刪除、複製、搬移與重新命名。每個操作在自己的執行緒上執行，
//! 介面（進度、同名衝突、錯誤）由 `dialogs` 以系統樣式顯示。

use std::collections::HashMap;
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFeatureUnsupportedError, NSFileManager};

use super::transfer::{Answer, Job, Kind, Progress, display_name, rename_exclusive};
use super::{dialogs, file_url, transfer as engine};
use crate::i18n::{fill, t};

type Done = Box<dyn FnOnce() + Send>;

fn spawn(work: impl FnOnce() + Send + 'static, done: Done) {
    std::thread::spawn(move || {
        autoreleasepool(|_| work());
        done();
    });
}

/// 執行期間顯示進度視窗。
fn with_progress<T>(title: &'static str, work: impl FnOnce(&Progress) -> T) -> T {
    /// 就算途中發生 panic，也要關掉視窗。
    struct Finish(Arc<Progress>);
    impl Drop for Finish {
        fn drop(&mut self) {
            self.0.finished.store(true, Ordering::Relaxed);
        }
    }
    let finish = Finish(Arc::default());
    dialogs::show_progress(title, finish.0.clone());
    work(&finish.0)
}

/// 移到垃圾桶；磁碟沒有垃圾桶時錯誤種類為 `Unsupported`。
fn trash(path: &Path) -> Result<()> {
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

/// 對話框標題用：單一項目顯示名稱，多個顯示數量。
fn summary(paths: &[PathBuf]) -> String {
    match paths {
        [path] => fill("「{name}」", &[("name", display_name(path))]),
        _ => fill("{count} 個項目", &[("count", paths.len().to_string())]),
    }
}

fn remove_all(paths: &[PathBuf]) {
    let mut errors = Vec::new();
    with_progress("正在刪除", |progress| {
        for path in paths {
            if engine::remove(path, progress, &mut errors).is_err() {
                break;
            }
        }
    });
    dialogs::report("有些項目無法刪除", &errors);
}

fn confirm_removal(paths: &[PathBuf], detail: &'static str) -> bool {
    let title = fill("要永久刪除{items}嗎？", &[("items", summary(paths))]);
    dialogs::confirm(title, t(detail).to_owned(), t("永久刪除"))
}

pub fn delete(paths: Vec<PathBuf>, permanent: bool, done: Done) {
    let work = move || {
        if permanent {
            if confirm_removal(&paths, "這個動作無法復原。") {
                remove_all(&paths);
            }
            return;
        }
        let mut errors = Vec::new();
        let mut unsupported = Vec::new();
        with_progress("正在移到垃圾桶", |progress| {
            for path in &paths {
                if progress.cancelled() {
                    break;
                }
                progress.set_name(path);
                match trash(path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == ErrorKind::Unsupported => unsupported.push(path.clone()),
                    Err(e) => errors.push((path.clone(), e.to_string())),
                }
            }
        });
        dialogs::report("有些項目無法移到垃圾桶", &errors);
        if !unsupported.is_empty()
            && confirm_removal(&unsupported, "這個磁碟沒有垃圾桶，刪除後無法復原。")
        {
            remove_all(&unsupported);
        }
    };
    spawn(work, done);
}

pub fn transfer(paths: Vec<PathBuf>, folder: PathBuf, moving: bool, done: Done) {
    let title = if moving {
        "正在搬移"
    } else {
        "正在複製"
    };
    let work = move || {
        let errors = with_progress(title, |progress| {
            if engine::needs_copy(&paths, &folder, moving) {
                let total = engine::measure(&paths, progress);
                progress.total.store(total, Ordering::Relaxed);
            }
            // 「套用到其他同名項目」依種類分開記：取代檔案不代表同意合併資料夾
            let mut remembered: HashMap<&'static str, Answer> = HashMap::new();
            let mut ask = |source: &Path, target: &Path, kind: Kind| {
                let key = match kind {
                    Kind::File => "file",
                    Kind::Folder => "folder",
                    Kind::Mixed => "mixed",
                };
                if let Some(&answer) = remembered.get(key) {
                    return answer;
                }
                let (answer, all) = dialogs::ask_conflict(source, target, kind);
                if all {
                    remembered.insert(key, answer);
                }
                answer
            };
            let mut job = Job {
                progress,
                ask: &mut ask,
                trash: &trash,
                errors: Vec::new(),
            };
            // 取消時已經完成的項目保留，沒做完的不留下痕跡
            let _ = job.run(&paths, &folder, moving);
            job.errors
        });
        let title = if moving {
            "有些項目無法搬移"
        } else {
            "有些項目無法複製"
        };
        dialogs::report(title, &errors);
    };
    spawn(work, done);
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

/// 名稱不能用時回傳原因。
fn invalid_name(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() || name == "." || name == ".." {
        Some(t("名稱不能是空白或只有點。"))
    } else if name.contains(['/', '\0']) {
        Some(t("名稱不能包含「/」。"))
    } else {
        None
    }
}

fn rename_item(path: &Path, name: &str) -> Result<()> {
    let target = path.with_file_name(name);
    match rename_exclusive(path, &target) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            // 只改大小寫時，不分大小寫的磁碟會說目標已經存在
            let old = path.file_name().unwrap_or_default().to_string_lossy();
            let same = old != name
                && old.to_lowercase() == name.to_lowercase()
                && engine::same_file(&path.symlink_metadata()?, &target.symlink_metadata()?);
            if same {
                std::fs::rename(path, &target)
            } else {
                Err(e)
            }
        }
        result => result,
    }
}

pub fn rename(path: PathBuf, name: String, done: Done) {
    let work = move || {
        let title = || {
            fill(
                "無法把「{old}」改名為「{new}」",
                &[("old", display_name(&path)), ("new", name.clone())],
            )
        };
        if display_name(&path) == name {
            return;
        }
        if let Some(reason) = invalid_name(&name) {
            dialogs::message(title(), reason.to_owned());
            return;
        }
        match rename_item(&path, &name) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                dialogs::message(title(), t("這個位置已經有同名的項目。").to_owned());
            }
            Err(e) => dialogs::message(title(), e.to_string()),
        }
    };
    spawn(work, done);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("mfm-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        assert!(rename_item(&a, "b.txt").is_err());
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b");
        // 只改大小寫
        rename_item(&a, "A.txt").unwrap();
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(names.contains(&"A.txt".into()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_bad_names() {
        for name in ["", " ", ".", "..", "a/b"] {
            assert!(invalid_name(name).is_some(), "{name}");
        }
        assert!(invalid_name("中文.txt").is_none());
    }
}
