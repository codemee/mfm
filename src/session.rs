//! 多個視窗各自的版面檔，以及下次開啟時要還原哪些視窗。
//!
//! 每個視窗是獨立的程序，在設定資料夾的 `windows` 裡各有一個編號：
//!
//! - `編號.ron`：開著的視窗；程序不在了表示它沒有正常關閉（當機、關機）。
//! - `編號.closed.ron`：關閉的視窗，修改時間就是關閉的時間。
//! - `編號.lock`：視窗開著時由它的程序鎖住。
//!
//! 使用者只能逐一關閉視窗，看不出是關掉其中一個還是要全部結束，所以用時間分辨：
//! 關閉超過 [`KEEP`] 而還有其他視窗開著，就由那些視窗刪除它的版面檔。
//! 沒有視窗開著時留下的檔案，就是下次要一起還原的。

use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use crate::config::{self, Store, Window};

/// 視窗關閉後，版面檔保留多久才算是使用者不要的。
const KEEP: Duration = Duration::from_secs(60);
/// 開啟指定編號的視窗；還原其他視窗時由 mfm 自己使用。
const WINDOW_ARG: &str = "--window";

/// 啟動時決定的內容。
pub struct Start {
    pub session: Session,
    pub window: Window,
    pub store: Store,
}

/// 這個視窗的版面檔。
pub struct Session {
    /// 設定資料夾；`None` 表示不保存。
    dir: Option<PathBuf>,
    id: u32,
    lock: Option<File>,
    saved: String,
}

/// `windows` 裡的一個版面檔。
#[derive(Clone, Copy)]
struct Entry {
    id: u32,
    closed: bool,
    modified: SystemTime,
}

fn windows_dir(dir: &Path) -> PathBuf {
    dir.join("windows")
}

fn layout_path(dir: &Path, id: u32, closed: bool) -> PathBuf {
    let suffix = if closed { ".closed.ron" } else { ".ron" };
    windows_dir(dir).join(format!("{id}{suffix}"))
}

fn lock_path(dir: &Path, id: u32) -> PathBuf {
    windows_dir(dir).join(format!("{id}.lock"))
}

/// `windows` 裡的版面檔與鎖定檔（只有編號）。
fn scan(dir: &Path) -> (Vec<Entry>, Vec<u32>) {
    let (mut entries, mut locks) = (Vec::new(), Vec::new());
    for file in fs::read_dir(windows_dir(dir))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = file.file_name();
        let Some((id, kind)) = name.to_str().and_then(|n| n.split_once('.')) else {
            continue;
        };
        let Ok(id) = id.parse() else { continue };
        let closed = match kind {
            "ron" => false,
            "closed.ron" => true,
            "lock" => {
                locks.push(id);
                continue;
            }
            _ => continue,
        };
        let modified = file.metadata().and_then(|m| m.modified());
        entries.push(Entry {
            id,
            closed,
            modified: modified.unwrap_or(SystemTime::UNIX_EPOCH),
        });
    }
    (entries, locks)
}

/// 鎖住這個編號；`Err` 表示有其他程序正在使用。檔案系統不支援鎖定時回傳 `Ok(None)`。
fn claim(dir: &Path, id: u32) -> Result<Option<File>, ()> {
    let _ = fs::create_dir_all(windows_dir(dir));
    let Ok(file) = config::open_lock(&lock_path(dir, id)) else {
        return Ok(None);
    };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Err(()),
        Err(TryLockError::Error(_)) => Ok(None),
    }
}

/// 這個編號的視窗是不是開著。無法判斷時當成開著，才不會重複開啟同一個視窗。
fn is_live(dir: &Path, id: u32) -> bool {
    !matches!(claim(dir, id), Ok(Some(_)))
}

/// 刪除關閉太久的版面檔。只由開著的視窗呼叫。
fn prune(dir: &Path) {
    let expired = |e: &Entry| e.closed && e.modified.elapsed().is_ok_and(|age| age > KEEP);
    // 平常沒有東西要刪，不必鎖定
    if !scan(dir).0.iter().any(expired) {
        return;
    }
    let _lock = config::lock(dir);
    for entry in scan(dir).0.iter().filter(|e| expired(e)) {
        let _ = fs::remove_file(layout_path(dir, entry.id, true));
    }
}

/// 決定這個程序要開哪個視窗，回傳它的版面，以及要另外開啟的視窗。
/// `None` 表示指定的視窗已經開著或不存在。
fn open(dir: &Path, wanted: Option<u32>) -> Option<(Session, Window, Vec<u32>)> {
    let _lock = config::lock(dir);
    let (mut entries, locks) = scan(dir);
    // 新的在前
    entries.sort_by_key(|e| std::cmp::Reverse(e.modified));
    let live: Vec<u32> = locks
        .iter()
        .copied()
        .filter(|&id| is_live(dir, id))
        .collect();
    let mut idle = entries.iter().filter(|e| !live.contains(&e.id));
    let mine = match wanted {
        Some(id) => Some(idle.find(|e| e.id == id)?),
        // 已經有視窗開著時，優先接回剛關閉或沒有正常關閉的那一個
        None => idle.next(),
    };
    let others = if wanted.is_none() && live.is_empty() {
        idle.map(|e| e.id).collect()
    } else {
        Vec::new()
    };
    // 改成開著的狀態，才不會在視窗開好之前被當成過期而刪除
    for entry in entries.iter().filter(|e| e.closed) {
        if others.contains(&entry.id) || mine.is_some_and(|m| m.id == entry.id) {
            let _ = fs::rename(
                layout_path(dir, entry.id, true),
                layout_path(dir, entry.id, false),
            );
        }
    }
    let (id, source) = match mine {
        Some(entry) => (entry.id, layout_path(dir, entry.id, false)),
        None => {
            let used = |id: &u32| live.contains(id) || entries.iter().any(|e| e.id == *id);
            let id = (1..).find(|id| !used(id))?;
            // 新視窗從最近有變動的視窗複製版面；還沒有任何版面檔時沿用舊版的設定
            let source = match entries.first() {
                Some(entry) => layout_path(dir, entry.id, entry.closed),
                None => dir.join(config::LEGACY),
            };
            (id, source)
        }
    };
    let mut window: Window = config::read(&source).unwrap_or_default();
    // 更早的版本把「與 FEditor 相同」記在這裡，已經移到共用設定
    if window.preview_colors == "feditor" {
        window.preview_colors.clear();
    }
    let session = Session {
        dir: Some(dir.to_path_buf()),
        id,
        lock: claim(dir, id).ok()?,
        saved: String::new(),
    };
    Some((session, window, others))
}

/// 用另一個程序開啟指定編號的視窗。
fn spawn(id: u32) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut command = Command::new(exe);
    command
        .arg(WINDOW_ARG)
        .arg(id.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // 從終端機啟動時，按 Ctrl+C 不會連帶結束其他視窗
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    if let Ok(mut child) = command.spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// 命令列參數：要還原的視窗編號，或要顯示的資料夾。
pub fn parse_args(mut args: impl Iterator<Item = OsString>) -> (Option<u32>, Option<PathBuf>) {
    let Some(first) = args.next() else {
        return (None, None);
    };
    if first == WINDOW_ARG {
        let id = args.next().and_then(|id| id.to_str()?.parse().ok());
        return (id, None);
    }
    (None, Some(first.into()))
}

/// 開啟這個程序的視窗，並一起還原上次的其他視窗。
/// `None` 表示指定的視窗不需要再開。
pub fn start(dir: Option<PathBuf>, wanted: Option<u32>) -> Option<Start> {
    let (session, window, others) = match &dir {
        Some(dir) => open(dir, wanted)?,
        None => {
            let session = Session {
                dir: None,
                id: 1,
                lock: None,
                saved: String::new(),
            };
            (session, Window::default(), Vec::new())
        }
    };
    // 先建立共用設定檔，其他視窗才不會同時從舊版的設定轉換
    let store = Store::open(dir);
    for id in others {
        spawn(id);
    }
    Some(Start {
        session,
        window,
        store,
    })
}

impl Session {
    /// 有變動才寫入；順便清掉已經確定不要的視窗。
    pub fn save(&mut self, window: &Window) {
        let Some(dir) = &self.dir else { return };
        prune(dir);
        if let Ok(text) = ron::to_string(window)
            && text != self.saved
            && config::write_text(&layout_path(dir, self.id, false), &text)
        {
            self.saved = text;
        }
    }

    /// 視窗關閉：保存最後的版面，並記下關閉的時間。
    pub fn close(&mut self, window: &Window) {
        // 沒有變動也要重寫，修改時間才會是現在
        self.saved.clear();
        self.save(window);
        let Some(dir) = &self.dir else { return };
        let _lock = config::lock(dir);
        let _ = fs::rename(
            layout_path(dir, self.id, false),
            layout_path(dir, self.id, true),
        );
        self.lock = None;
        let _ = fs::remove_file(lock_path(dir, self.id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::temp_dir;

    fn window(width: f32) -> Window {
        Window {
            window_size: [width, 600.0],
            ..Default::default()
        }
    }

    /// 開一個視窗，內容改成指定的寬度。
    fn open_as(dir: &Path, width: f32) -> Session {
        let (mut session, _, others) = open(dir, None).unwrap();
        assert!(others.is_empty());
        session.save(&window(width));
        session
    }

    /// 把關閉的時間往前移。
    fn age(dir: &Path, id: u32, by: Duration) {
        let file = File::options()
            .write(true)
            .open(layout_path(dir, id, true))
            .unwrap();
        file.set_modified(SystemTime::now() - by).unwrap();
    }

    /// 重新開啟，回傳還原的各個視窗的寬度。
    fn restore(dir: &Path) -> Vec<f32> {
        let (first, window, others) = open(dir, None).unwrap();
        let mut sessions = vec![first];
        let mut widths = vec![window.window_size[0]];
        for id in others {
            let (session, window, more) = open(dir, Some(id)).unwrap();
            assert!(more.is_empty());
            sessions.push(session);
            widths.push(window.window_size[0]);
        }
        widths.sort_by(f32::total_cmp);
        widths
    }

    #[test]
    fn windows_closed_together_are_restored_together() {
        let dir = temp_dir("together");
        let mut a = open_as(&dir, 700.0);
        let mut b = open_as(&dir, 800.0);
        let mut c = open_as(&dir, 900.0);
        a.close(&window(700.0));
        age(&dir, a.id, KEEP / 2);
        b.close(&window(800.0));
        c.close(&window(901.0));
        // 隔很久才再次開啟也一樣
        for id in [a.id, b.id, c.id] {
            age(&dir, id, KEEP * 100);
        }
        assert_eq!(restore(&dir), [700.0, 800.0, 901.0]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn window_closed_earlier_is_forgotten() {
        let dir = temp_dir("earlier");
        let mut a = open_as(&dir, 700.0);
        let mut b = open_as(&dir, 800.0);
        a.close(&window(700.0));
        age(&dir, a.id, KEEP * 2);
        // 關閉時才發現過期，沒有等到自動保存也一樣
        b.close(&window(800.0));
        assert_eq!(restore(&dir), [800.0]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn killed_windows_are_restored() {
        let dir = temp_dir("killed");
        let a = open_as(&dir, 700.0);
        let b = open_as(&dir, 800.0);
        // 程序結束時系統會解除鎖定，但不會執行關閉的步驟
        drop((a, b));
        assert_eq!(restore(&dir), [700.0, 800.0]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_window_copies_an_open_one_and_saves_separately() {
        let dir = temp_dir("copy");
        let a = open_as(&dir, 700.0);
        let (mut b, copied, others) = open(&dir, None).unwrap();
        assert!(others.is_empty());
        assert_ne!(a.id, b.id);
        assert_eq!(copied.window_size[0], 700.0);
        b.save(&window(800.0));
        let saved: Window = config::read(&layout_path(&dir, a.id, false)).unwrap();
        assert_eq!(saved.window_size[0], 700.0);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn just_closed_window_is_reopened_once() {
        let dir = temp_dir("reopen");
        let mut a = open_as(&dir, 700.0);
        let mut b = open_as(&dir, 800.0);
        a.close(&window(700.0));
        let (mut again, window_a, others) = open(&dir, None).unwrap();
        assert!(others.is_empty());
        assert_eq!(window_a.window_size[0], 700.0);
        again.close(&window(700.0));
        b.close(&window(800.0));
        assert_eq!(restore(&dir), [700.0, 800.0]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_window_is_not_opened_twice() {
        let dir = temp_dir("twice");
        let a = open_as(&dir, 700.0);
        assert!(open(&dir, Some(a.id)).is_none());
        assert!(open(&dir, Some(99)).is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn legacy_layout_is_used_once() {
        let dir = temp_dir("legacy-window");
        let legacy = Window {
            preview_colors: "feditor".into(),
            ..window(950.0)
        };
        let text = ron::to_string(&legacy).unwrap();
        fs::write(dir.join(config::LEGACY), text).unwrap();
        let (mut a, copied, _) = open(&dir, None).unwrap();
        assert_eq!(copied.window_size[0], 950.0);
        assert!(copied.preview_colors.is_empty());
        a.close(&window(640.0));
        assert_eq!(restore(&dir), [640.0]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn arguments() {
        let parse = |args: &[&str]| parse_args(args.iter().map(OsString::from));
        assert_eq!(parse(&[]), (None, None));
        assert_eq!(parse(&["--window", "3"]), (Some(3), None));
        assert_eq!(parse(&["照片"]), (None, Some("照片".into())));
    }
}
