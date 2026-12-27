//! 背景列目錄與目錄監看。網路磁碟逾時只會卡住背景執行緒，不影響介面。

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use eframe::egui;
use notify::{RecursiveMode, Watcher};

use crate::platform;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hidden: bool,
    /// 資源回收筒裡的項目才有；這時 `path` 是在回收筒裡的位置，`modified` 是刪除的時間。
    pub trashed: Option<Origin>,
}

/// 丟進資源回收筒之前的位置；系統沒有記錄時為 `None`。
#[derive(Clone, Debug)]
pub struct Origin(pub Option<PathBuf>);

pub struct Listing {
    pub entries: Result<Vec<Entry>, String>,
    /// 存活期間持續監看該資料夾（資源回收筒則是每個磁碟的）。
    pub watcher: Option<platform::Watch>,
}

fn read(path: &Path) -> std::io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for item in std::fs::read_dir(path)? {
        out.extend(item.and_then(|item| entry_of(&item)));
    }
    Ok(out)
}

/// 列目錄時讀到的項目。
pub fn entry_of(item: &std::fs::DirEntry) -> std::io::Result<Entry> {
    // Windows 上 DirEntry::metadata 不需額外的系統呼叫
    Ok(describe(item.path(), item.metadata()?))
}

/// 單獨讀取一個項目。
pub fn entry(path: PathBuf) -> std::io::Result<Entry> {
    let meta = path.symlink_metadata()?;
    Ok(describe(path, meta))
}

/// `meta` 是項目本身的資訊，還沒有跟著符號連結走。
fn describe(path: PathBuf, mut meta: std::fs::Metadata) -> Entry {
    let name = path.file_name().unwrap_or_default();
    let name = name.to_string_lossy().into_owned();
    let hidden = platform::is_hidden(&name, &meta);
    // 符號連結與目錄連接點：是否為資料夾看它指向的目標
    if meta.file_type().is_symlink()
        && let Ok(target) = std::fs::metadata(&path)
    {
        meta = target;
    }
    Entry {
        name,
        is_dir: platform::is_folder(&path, &meta),
        size: meta.len(),
        modified: meta.modified().ok(),
        hidden,
        path,
        trashed: None,
    }
}

/// 列出所有磁碟的資源回收筒。
fn read_trash() -> Result<Vec<Entry>, String> {
    let items = platform::trash_items()?;
    // 列出之後可能剛好被清掉
    let entries = items.into_iter().filter_map(|item| {
        let entry = entry(item.bin).ok()?;
        Some(Entry {
            name: item.name,
            modified: item.deleted,
            // 隱藏檔也要看得到，才知道清空時會刪除什麼
            hidden: false,
            trashed: Some(Origin(item.from)),
            ..entry
        })
    });
    Ok(entries.collect())
}

/// 資料夾樹的節點。
pub struct Folder {
    pub path: PathBuf,
    pub name: String,
    pub hidden: bool,
}

fn read_folders(path: &Path) -> Vec<Folder> {
    let mut entries = read(path).unwrap_or_default();
    entries.retain(|e| e.is_dir);
    sort(&mut entries, SortKey::Name, true);
    entries
        .into_iter()
        .map(|e| Folder {
            path: e.path,
            name: e.name,
            hidden: e.hidden,
        })
        .collect()
}

/// 在背景列出子資料夾。
pub fn load_folders(path: PathBuf, ctx: egui::Context) -> Receiver<Vec<Folder>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(read_folders(&path));
        ctx.request_repaint();
    });
    rx
}

/// 在背景列出資料夾；之後資料夾有變動時會設定 `dirty` 並喚醒介面。
pub fn load(path: PathBuf, dirty: Arc<AtomicBool>, ctx: egui::Context) -> Receiver<Listing> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        // 先開始監看再列目錄，中間發生的變動才不會漏掉
        let (watcher_ctx, changed) = (ctx.clone(), dirty.clone());
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_ok_and(|e| !e.kind.is_access()) {
                changed.store(true, AtomicOrdering::Relaxed);
                watcher_ctx.request_repaint();
            }
        })
        .ok()
        .and_then(|mut w| {
            if platform::is_trash(&path) {
                for folder in platform::trash_folders() {
                    // 有的磁碟不能監看時，其他的還是要看
                    let _ = w.watch(&folder, RecursiveMode::NonRecursive);
                }
            } else {
                w.watch(&path, RecursiveMode::NonRecursive).ok()?;
            }
            Some(platform::Watch::new(&path, w, dirty))
        });
        let entries = if platform::is_trash(&path) {
            read_trash()
        } else {
            read(&path).map_err(|e| e.to_string())
        };
        let _ = tx.send(Listing { entries, watcher });
        ctx.request_repaint();
    });
    rx
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SortKey {
    #[default]
    Name,
    Modified,
    Kind,
    Size,
}

/// 與檔案總管相近的自然排序：不分大小寫，連續數字依數值大小比較。
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut a = a.chars().peekable();
    let mut b = b.chars().peekable();
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.next_if(char::is_ascii_digit) {
                        s.push(c);
                    }
                    s.trim_start_matches('0').to_owned()
                };
                let (x, y) = (take(&mut a), take(&mut b));
                match x.len().cmp(&y.len()).then_with(|| x.cmp(&y)) {
                    Ordering::Equal => {}
                    other => return other,
                }
            }
            (Some(x), Some(y)) => {
                match x.to_lowercase().cmp(y.to_lowercase()) {
                    Ordering::Equal => {}
                    other => return other,
                }
                a.next();
                b.next();
            }
        }
    }
}

pub fn extension(entry: &Entry) -> String {
    if entry.is_dir {
        return String::new();
    }
    entry
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// 資料夾永遠排在檔案前面，方向只影響同類之間的順序。
pub fn sort(entries: &mut [Entry], key: SortKey, ascending: bool) {
    entries.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            let ord = match key {
                SortKey::Name => Ordering::Equal,
                SortKey::Modified => a.modified.cmp(&b.modified),
                SortKey::Kind => extension(a).cmp(&extension(b)),
                SortKey::Size => a.size.cmp(&b.size),
            }
            .then_with(|| natural_cmp(&a.name, &b.name));
            if ascending { ord } else { ord.reverse() }
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_dir: bool, size: u64) -> Entry {
        Entry {
            name: name.into(),
            path: PathBuf::from(name),
            is_dir,
            size,
            modified: None,
            hidden: false,
            trashed: None,
        }
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["file10", "File2", "file1", "a", "檔案"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["a", "file1", "File2", "file10", "檔案"]);
    }

    #[test]
    fn folders_stay_first_in_both_directions() {
        let mut v = vec![
            entry("big", false, 9),
            entry("dir", true, 0),
            entry("small", false, 1),
        ];
        let names = |v: &[Entry]| v.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        sort(&mut v, SortKey::Size, true);
        assert_eq!(names(&v), ["dir", "small", "big"]);
        sort(&mut v, SortKey::Size, false);
        assert_eq!(names(&v), ["dir", "big", "small"]);
    }

    #[test]
    fn lists_a_folder() {
        let dir = std::env::temp_dir().join(format!("mfm-list-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "abc").unwrap();
        let mut v = read(&dir).unwrap();
        sort(&mut v, SortKey::Name, true);
        assert_eq!(v.len(), 2);
        assert!(v[0].is_dir);
        assert_eq!(v[1].size, 3);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
