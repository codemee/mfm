//! 在背景逐層尋找名稱符合的檔案與資料夾，找到多少就先送出多少。

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::fs::{self, Entry};
use crate::platform;

/// 結果的數量上限，條件太寬時才不會佔滿記憶體。
pub const LIMIT: usize = 10_000;
/// 每隔這麼久把找到的項目送給介面一次。
const BATCH_INTERVAL: Duration = Duration::from_millis(150);

/// 以空白分隔的詞；每個詞都要出現在名稱中，不分大小寫。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Words(Vec<String>);

impl Words {
    pub fn new(text: &str) -> Self {
        Self(
            text.to_lowercase()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn matches(&self, name: &str) -> bool {
        if self.is_empty() {
            return true;
        }
        let name = name.to_lowercase();
        self.0.iter().all(|word| name.contains(word))
    }
}

/// 搜尋條件；改變時要重新搜尋。
#[derive(Clone, PartialEq, Eq)]
pub struct Query {
    pub words: Words,
    /// 也找隱藏的項目，以及隱藏資料夾裡面。
    pub hidden: bool,
}

/// 重新搜尋時先檢查的項目，不必等整個搜尋結束，畫面就能跟上檔案操作。
#[derive(Default)]
pub struct Recheck {
    /// 目前列出的項目。
    pub listed: Vec<PathBuf>,
    /// 剛改名的項目。
    pub renamed: Option<PathBuf>,
}

pub enum Message {
    Rechecked {
        missing: HashSet<PathBuf>,
        renamed: Option<Entry>,
    },
    Found(Vec<Entry>),
    Done {
        /// 超過 [`LIMIT`]，後面的沒有列出。
        truncated: bool,
        /// 沒有權限等原因而讀不到的資料夾數量。
        unreadable: usize,
    },
}

/// 進行中的搜尋；丟棄時背景工作會停止。
pub struct Task {
    pub messages: Receiver<Message>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

pub fn start(root: PathBuf, query: Query, recheck: Recheck, ctx: egui::Context) -> Task {
    let (tx, messages) = channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let walk = Walk {
        query,
        limit: LIMIT,
        cancelled: cancelled.clone(),
        tx,
        ctx,
    };
    std::thread::spawn(move || walk.run(&root, recheck));
    Task {
        messages,
        cancelled,
    }
}

struct Walk {
    query: Query,
    limit: usize,
    cancelled: Arc<AtomicBool>,
    tx: Sender<Message>,
    ctx: egui::Context,
}

impl Walk {
    fn send(&self, message: Message) {
        let _ = self.tx.send(message);
        self.ctx.request_repaint();
    }

    fn run(&self, root: &Path, recheck: Recheck) {
        if !recheck.listed.is_empty() || recheck.renamed.is_some() {
            let missing = recheck
                .listed
                .into_iter()
                .filter(|p| p.symlink_metadata().is_err())
                .collect();
            let renamed = recheck
                .renamed
                .and_then(|p| fs::entry(p).ok())
                .filter(|e| self.query.words.matches(&e.name));
            self.send(Message::Rechecked { missing, renamed });
        }
        // 先找完淺層再往下，離目前資料夾近的項目會先出現
        let mut folders = VecDeque::from([root.to_path_buf()]);
        let mut batch = Vec::new();
        let mut sent = Instant::now();
        let mut found = 0;
        let mut unreadable = 0;
        let mut truncated = false;
        'walk: while let Some(folder) = folders.pop_front() {
            let Ok(items) = std::fs::read_dir(&folder) else {
                unreadable += 1;
                continue;
            };
            for item in items.flatten() {
                if self.cancelled.load(Ordering::Relaxed) {
                    return;
                }
                let matched = self
                    .query
                    .words
                    .matches(&item.file_name().to_string_lossy());
                // 符號連結與目錄連接點不進去，避免繞圈子和重複的結果
                let folder = item.file_type().is_ok_and(|t| t.is_dir());
                // 其他檔案不必多花時間讀取大小與日期
                if !matched && !folder {
                    continue;
                }
                let Ok(entry) = fs::entry_of(&item) else {
                    continue;
                };
                if entry.hidden && !self.query.hidden {
                    continue;
                }
                if folder && entry.is_dir && !platform::is_virtual_folder(&entry.path) {
                    folders.push_back(entry.path.clone());
                }
                if matched {
                    if found == self.limit {
                        truncated = true;
                        break 'walk;
                    }
                    found += 1;
                    batch.push(entry);
                }
                if !batch.is_empty() && sent.elapsed() >= BATCH_INTERVAL {
                    self.send(Message::Found(std::mem::take(&mut batch)));
                    sent = Instant::now();
                }
            }
        }
        self.send(Message::Found(batch));
        self.send(Message::Done {
            truncated,
            unreadable,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mfm-search-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 直接在這個執行緒搜尋，回傳相對路徑（依找到的順序）與是否超過上限。
    fn search(root: &Path, text: &str, hidden: bool, limit: usize) -> (Vec<PathBuf>, bool) {
        let (tx, rx) = channel();
        let walk = Walk {
            query: Query {
                words: Words::new(text),
                hidden,
            },
            limit,
            cancelled: Arc::default(),
            tx,
            ctx: egui::Context::default(),
        };
        walk.run(root, Recheck::default());
        let mut paths = Vec::new();
        let mut done = None;
        for message in rx.try_iter() {
            match message {
                Message::Found(entries) => paths.extend(
                    entries
                        .into_iter()
                        .map(|e| e.path.strip_prefix(root).unwrap().to_path_buf()),
                ),
                Message::Done { truncated, .. } => done = Some(truncated),
                Message::Rechecked { .. } => unreachable!(),
            }
        }
        (paths, done.unwrap())
    }

    #[test]
    fn finds_names_in_subfolders() {
        let dir = folder("names");
        std::fs::create_dir_all(dir.join("甲/報告夾")).unwrap();
        std::fs::write(dir.join("甲/報告夾/報告 2026.PDF"), "").unwrap();
        std::fs::write(dir.join("甲/notes.txt"), "").unwrap();
        std::fs::write(dir.join("報告.pdf"), "").unwrap();
        // 淺層的先出現，資料夾也會列出
        let (paths, _) = search(&dir, "報告", false, LIMIT);
        let expected = ["報告.pdf", "甲/報告夾", "甲/報告夾/報告 2026.PDF"];
        assert_eq!(paths, expected.map(PathBuf::from));
        // 每個詞都要符合，不分大小寫
        let (paths, _) = search(&dir, "pdf 2026", false, LIMIT);
        assert_eq!(paths, [PathBuf::from("甲/報告夾/報告 2026.PDF")]);
        // 上層資料夾的名稱符合不算
        assert!(search(&dir, "甲 notes", false, LIMIT).0.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stops_at_the_limit() {
        let dir = folder("limit");
        for i in 0..5 {
            std::fs::write(dir.join(format!("{i}.txt")), "").unwrap();
        }
        let (paths, truncated) = search(&dir, "txt", false, 3);
        assert_eq!((paths.len(), truncated), (3, true));
        let (paths, truncated) = search(&dir, "txt", false, 5);
        assert_eq!((paths.len(), truncated), (5, false));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn skips_hidden_folders_and_links() {
        let dir = folder("links");
        std::fs::create_dir_all(dir.join(".git/a")).unwrap();
        std::fs::write(dir.join(".git/a/x.txt"), "").unwrap();
        std::fs::create_dir(dir.join("b")).unwrap();
        std::fs::write(dir.join("b/x.txt"), "").unwrap();
        // 指回上層的連結不能造成無窮迴圈，連結本身符合時仍要列出
        std::os::unix::fs::symlink(&dir, dir.join("b/x-loop")).unwrap();
        let sorted = |hidden| {
            let mut paths = search(&dir, "x", hidden, LIMIT).0;
            paths.sort();
            paths
        };
        assert_eq!(sorted(false), ["b/x-loop", "b/x.txt"].map(PathBuf::from));
        assert_eq!(
            sorted(true),
            [".git/a/x.txt", "b/x-loop", "b/x.txt"].map(PathBuf::from)
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
