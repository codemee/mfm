//! 複製與搬移的核心，不含介面。原則：
//!
//! - 絕不默默覆蓋：就位一律用「目標存在就失敗」的改名，撞名時交給 [`Job::ask`] 決定。
//! - 內容先寫進目標資料夾裡的暫存檔，完成才改成正式名稱，取消時不會留下半個檔案。
//! - 使用者選「取代」時，原有的檔案先移到垃圾桶。
//! - 跨磁碟搬移等整個項目都複製成功才刪除來源，而且只刪複製後沒有再變動的檔案。

use std::ffi::{CStr, CString, OsString, c_char, c_int, c_void};
use std::fs::{self, Metadata};
use std::io::{Error, ErrorKind, Result};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::i18n::t;

/// 背景工作與進度視窗共用的狀態。
#[derive(Default)]
pub struct Progress {
    /// 總位元組數；0 表示還不知道。
    pub total: AtomicU64,
    pub done: AtomicU64,
    pub cancel: AtomicBool,
    pub finished: AtomicBool,
    pub name: Mutex<String>,
}

impl Progress {
    pub fn set_name(&self, path: &Path) {
        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = display_name(path);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

pub fn display_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// 兩邊都是檔案，可以取代。
    File,
    /// 兩邊都是資料夾，可以合併。
    Folder,
    /// 一邊是檔案、一邊是資料夾，只能保留兩者或略過。
    Mixed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    KeepBoth,
    /// 檔案為取代，資料夾為合併。
    Overwrite,
    Skip,
    Stop,
}

/// 使用者按了取消或停止。
#[derive(Debug)]
pub struct Cancelled;

/// `Ok(true)` 表示整個項目都處理完，`Ok(false)` 表示有略過或失敗的部分。
type Outcome = std::result::Result<bool, Cancelled>;

/// 已經複製好、等著刪除的來源。
struct Copied {
    path: PathBuf,
    is_dir: bool,
    stamp: Stamp,
}

type Stamp = (u64, i64, i64);

fn stamp(meta: &Metadata) -> Stamp {
    (meta.len(), meta.mtime(), meta.mtime_nsec())
}

pub struct Job<'a> {
    pub progress: &'a Progress,
    /// 撞名時詢問：（來源, 已經存在的項目, 種類）。
    pub ask: &'a mut dyn FnMut(&Path, &Path, Kind) -> Answer,
    /// 把被取代的檔案移到垃圾桶。
    pub trash: &'a dyn Fn(&Path) -> Result<()>,
    pub errors: Vec<(PathBuf, String)>,
}

fn c_path(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::from(ErrorKind::InvalidInput))
}

fn check(result: c_int) -> Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(Error::last_os_error())
    }
}

/// 改名；目標已經存在時失敗，不會覆蓋。
pub fn rename_exclusive(from: &Path, to: &Path) -> Result<()> {
    let (source, target) = (c_path(from)?, c_path(to)?);
    let result =
        check(unsafe { libc::renamex_np(source.as_ptr(), target.as_ptr(), libc::RENAME_EXCL) });
    match result {
        // 檔案系統（exFAT、部分網路磁碟）不支援時，自己先檢查
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) => {
            if to.symlink_metadata().is_ok() {
                return Err(ErrorKind::AlreadyExists.into());
            }
            fs::rename(from, to)
        }
        result => result,
    }
}

/// 同一個檔案（例如只差大小寫的名稱）。
pub fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

/// 改成不撞名的名稱：`檔案 2.txt`、`檔案 3.txt`…；`copy` 時為 `檔案 拷貝.txt`、`檔案 拷貝 2.txt`…
pub fn unique(target: &Path, is_dir: bool, copy: bool) -> PathBuf {
    let whole = target.file_name().unwrap_or_default().to_os_string();
    // 資料夾名稱裡的點不是副檔名；套件（.app 等）例外
    let split = !is_dir || super::is_package(target);
    let (stem, extension) = match (split, target.file_stem(), target.extension()) {
        (true, Some(stem), Some(extension)) => (stem.to_os_string(), Some(extension)),
        _ => (whole, None),
    };
    let mut number = if copy { 1 } else { 2 };
    loop {
        let mut name: OsString = stem.clone();
        if copy {
            name.push(t(" 拷貝"));
        }
        if number > 1 {
            name.push(format!(" {number}"));
        }
        if let Some(extension) = extension {
            name.push(".");
            name.push(extension);
        }
        let path = target.with_file_name(name);
        if path.symlink_metadata().is_err() {
            return path;
        }
        number += 1;
    }
}

/// 同一個資料夾裡不會撞名的隱藏暫存檔。
pub fn temporary(folder: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = folder.join(format!(".mfm-{}-{number}.partial", std::process::id()));
        if path.symlink_metadata().is_err() {
            return path;
        }
    }
}

struct CopyContext<'a> {
    progress: &'a Progress,
    base: u64,
}

extern "C" fn on_copy(
    what: c_int,
    stage: c_int,
    state: libc::copyfile_state_t,
    _source: *const c_char,
    _target: *const c_char,
    context: *mut c_void,
) -> c_int {
    // SAFETY: `context` 是 `copy_data` 傳入、在 `copyfile` 期間有效的 `CopyContext`
    let context = unsafe { &*context.cast::<CopyContext>() };
    if what == libc::COPYFILE_COPY_DATA && stage == libc::COPYFILE_PROGRESS {
        let mut copied: libc::off_t = 0;
        unsafe {
            libc::copyfile_state_get(
                state,
                libc::COPYFILE_STATE_COPIED as u32,
                (&raw mut copied).cast(),
            );
        }
        let done = context.base + copied.max(0) as u64;
        context.progress.done.store(done, Ordering::Relaxed);
    }
    if context.progress.cancelled() {
        libc::COPYFILE_QUIT
    } else {
        libc::COPYFILE_CONTINUE
    }
}

/// 連同權限、時間、延伸屬性複製一個檔案或符號連結；目標必須不存在。
fn copy_data(source: &Path, target: &Path, progress: &Progress) -> Result<()> {
    let (from, to) = (c_path(source)?, c_path(target)?);
    let context = CopyContext {
        progress,
        base: progress.done.load(Ordering::Relaxed),
    };
    let flags = libc::COPYFILE_METADATA
        | libc::COPYFILE_DATA
        | libc::COPYFILE_CLONE
        | libc::COPYFILE_EXCL
        | libc::COPYFILE_NOFOLLOW_SRC
        | libc::COPYFILE_NOFOLLOW_DST;
    unsafe {
        let state = libc::copyfile_state_alloc();
        libc::copyfile_state_set(
            state,
            libc::COPYFILE_STATE_STATUS_CB as u32,
            on_copy as *const c_void,
        );
        libc::copyfile_state_set(
            state,
            libc::COPYFILE_STATE_STATUS_CTX as u32,
            (&raw const context).cast(),
        );
        let result = check(libc::copyfile(from.as_ptr(), to.as_ptr(), state, flags));
        libc::copyfile_state_free(state);
        result
    }
}

fn copy_metadata(source: &Path, target: &Path) -> Result<()> {
    let (from, to) = (c_path(source)?, c_path(target)?);
    check(unsafe {
        libc::copyfile(
            from.as_ptr(),
            to.as_ptr(),
            std::ptr::null_mut(),
            libc::COPYFILE_METADATA,
        )
    })
}

const LOCKED: u32 = libc::UF_IMMUTABLE | libc::UF_APPEND;

fn set_flags(path: &CStr, flags: u32) {
    unsafe {
        libc::lchflags(path.as_ptr(), flags);
    }
}

/// 就位。鎖定的檔案不能改名，先解鎖、完成後再鎖回去。
fn settle(from: &Path, to: &Path, rename: impl Fn(&Path, &Path) -> Result<()>) -> Result<()> {
    use std::os::macos::fs::MetadataExt;
    let flags = from.symlink_metadata()?.st_flags();
    if flags & LOCKED == 0 {
        return rename(from, to);
    }
    set_flags(&c_path(from)?, flags & !LOCKED);
    rename(from, to)?;
    set_flags(&c_path(to)?, flags);
    Ok(())
}

/// 刪掉自己建立的暫存檔。
fn discard(path: &Path) {
    if let Ok(name) = c_path(path) {
        set_flags(&name, 0);
    }
    let _ = fs::remove_file(path);
}

/// 累計大小，不跟隨符號連結。
pub fn measure(paths: &[PathBuf], progress: &Progress) -> u64 {
    let mut total = 0;
    let mut queue = paths.to_vec();
    while let Some(path) = queue.pop() {
        if progress.cancelled() {
            break;
        }
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if meta.is_dir() {
            let items = fs::read_dir(&path).into_iter().flatten().flatten();
            queue.extend(items.map(|i| i.path()));
        } else {
            total += meta.len();
        }
    }
    total
}

fn device(path: &Path) -> Option<u64> {
    path.metadata().ok().map(|m| m.dev())
}

/// 是否需要逐檔複製（複製，或搬到其他磁碟）。
pub fn needs_copy(paths: &[PathBuf], folder: &Path, moving: bool) -> bool {
    let target = device(folder);
    !moving
        || paths
            .iter()
            .any(|p| p.symlink_metadata().ok().map(|m| m.dev()) != target)
}

impl Job<'_> {
    fn fail(&mut self, path: &Path, error: impl ToString) -> Outcome {
        self.errors.push((path.to_path_buf(), error.to_string()));
        Ok(false)
    }

    fn check_cancel(&self) -> std::result::Result<(), Cancelled> {
        if self.progress.cancelled() {
            Err(Cancelled)
        } else {
            Ok(())
        }
    }

    pub fn run(
        &mut self,
        sources: &[PathBuf],
        folder: &Path,
        moving: bool,
    ) -> std::result::Result<(), Cancelled> {
        for source in sources {
            self.top_level(source, folder, moving)?;
        }
        Ok(())
    }

    fn top_level(&mut self, source: &Path, folder: &Path, moving: bool) -> Outcome {
        self.check_cancel()?;
        let Some(name) = source.file_name() else {
            return self.fail(source, t("無法處理這個項目"));
        };
        let meta = match source.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) => return self.fail(source, error),
        };
        let folder = match folder.canonicalize() {
            Ok(folder) => folder,
            Err(error) => return self.fail(folder, error),
        };
        // 兩邊都用真實路徑比較，透過符號連結也不會繞進自己裡面
        if meta.is_dir()
            && source
                .canonicalize()
                .is_ok_and(|real| folder.starts_with(real))
        {
            return self.fail(source, t("不能放進自己或自己的子資料夾"));
        }
        let mut target = folder.join(name);
        let in_place = source
            .parent()
            .and_then(|p| p.canonicalize().ok())
            .is_some_and(|parent| parent == folder);
        if in_place {
            if moving {
                return Ok(true);
            }
            target = unique(&target, meta.is_dir(), true);
        }
        self.place(source, target, &meta, moving)
    }

    /// 把 `source` 放到 `target`，撞名時詢問。
    fn place(
        &mut self,
        source: &Path,
        mut target: PathBuf,
        meta: &Metadata,
        moving: bool,
    ) -> Outcome {
        loop {
            self.check_cancel()?;
            self.progress.set_name(source);
            if let Ok(existing) = target.symlink_metadata() {
                if same_file(meta, &existing) && !meta.is_dir() && meta.nlink() > 1 {
                    return self.fail(source, t("來源和目標是同一個檔案"));
                }
                let kind = match (meta.is_dir(), existing.is_dir()) {
                    // 套件（.app 等）看起來是一個檔案，不能合併內容
                    (true, true) if super::is_package(source) || super::is_package(&target) => {
                        Kind::Mixed
                    }
                    (true, true) => Kind::Folder,
                    (false, false) => Kind::File,
                    _ => Kind::Mixed,
                };
                match ((self.ask)(source, &target, kind), kind) {
                    (Answer::Stop, _) => return Err(Cancelled),
                    (Answer::KeepBoth, _) => target = unique(&target, meta.is_dir(), false),
                    (Answer::Overwrite, Kind::File) => {
                        return self.replace(source, &target, meta, moving);
                    }
                    (Answer::Overwrite, Kind::Folder) => {
                        return self.merge(source, &target, moving);
                    }
                    (Answer::Skip, _) | (Answer::Overwrite, Kind::Mixed) => return Ok(false),
                }
                continue;
            }
            if moving {
                match rename_exclusive(source, &target) {
                    Ok(()) => return Ok(true),
                    // 剛好有人建立了同名項目，回頭詢問
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                    Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {}
                    Err(e) => return self.fail(source, e),
                }
            }
            let mut copied = Vec::new();
            return match self.copy(source, &target, meta, &mut copied)? {
                Some(true) if moving => Ok(self.remove_copied(copied)),
                Some(complete) => Ok(complete),
                None => continue,
            };
        }
    }

    /// 複製一個項目（資料夾含內容）。`None` 表示目標剛好被別人建立了。
    fn copy(
        &mut self,
        source: &Path,
        target: &Path,
        meta: &Metadata,
        copied: &mut Vec<Copied>,
    ) -> std::result::Result<Option<bool>, Cancelled> {
        self.check_cancel()?;
        self.progress.set_name(source);
        let kind = meta.file_type();
        let mut complete = true;
        if kind.is_dir() {
            match fs::create_dir(target) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(None),
                Err(e) => return self.fail(source, e).map(Some),
            }
            let items = match fs::read_dir(source).and_then(|i| i.collect::<Result<Vec<_>>>()) {
                Ok(items) => items,
                Err(e) => return self.fail(source, e).map(Some),
            };
            for item in items {
                let path = item.path();
                match item.metadata() {
                    Ok(meta) => {
                        let target = target.join(item.file_name());
                        complete &= match self.copy(&path, &target, &meta, copied)? {
                            Some(complete) => complete,
                            None => self.fail(&path, t("目標已經有同名的項目"))?,
                        };
                    }
                    Err(e) => complete = self.fail(&path, e)?,
                }
            }
            // 內容都放好之後才套用，唯讀資料夾和修改時間才會正確
            if let Err(e) = copy_metadata(source, target) {
                complete = self.fail(source, e)?;
            }
        } else if kind.is_file() || kind.is_symlink() {
            let folder = target.parent().unwrap_or(target);
            let temp = temporary(folder);
            let base = self.progress.done.load(Ordering::Relaxed);
            let result = copy_data(source, &temp, self.progress)
                .and_then(|()| settle(&temp, target, rename_exclusive));
            if let Err(error) = result {
                discard(&temp);
                self.check_cancel()?;
                if error.kind() == ErrorKind::AlreadyExists {
                    self.progress.done.store(base, Ordering::Relaxed);
                    return Ok(None);
                }
                return self.fail(source, error).map(Some);
            }
            // 直接複製區塊（clone）時不會有進度回報
            self.progress
                .done
                .store(base + meta.len(), Ordering::Relaxed);
        } else {
            debug_assert!(
                kind.is_fifo()
                    || kind.is_socket()
                    || kind.is_block_device()
                    || kind.is_char_device()
            );
            return self.fail(source, t("不支援這種特殊檔案")).map(Some);
        }
        copied.push(Copied {
            path: source.to_path_buf(),
            is_dir: kind.is_dir(),
            stamp: stamp(meta),
        });
        Ok(Some(complete))
    }

    /// 取代檔案：新內容準備好之後，舊檔才移到垃圾桶。
    fn replace(&mut self, source: &Path, target: &Path, meta: &Metadata, moving: bool) -> Outcome {
        let folder = target.parent().unwrap_or(target);
        let direct = moving && device(folder) == Some(meta.dev());
        let mut copied = Vec::new();
        let ready = if direct {
            source.to_path_buf()
        } else {
            let temp = temporary(folder);
            match self.copy(source, &temp, meta, &mut copied) {
                Ok(Some(true)) => temp,
                Ok(_) => return Ok(false),
                Err(cancelled) => return Err(cancelled),
            }
        };
        // 沒有垃圾桶的磁碟（網路磁碟等）直接取代；這是使用者明確選擇的
        let result = match (self.trash)(target) {
            Ok(()) => settle(&ready, target, rename_exclusive),
            Err(_) => settle(&ready, target, |from, to| fs::rename(from, to)),
        };
        if let Err(error) = result {
            if !direct {
                discard(&ready);
            }
            return self.fail(source, error);
        }
        if moving && !direct {
            return Ok(self.remove_copied(copied));
        }
        Ok(true)
    }

    /// 合併資料夾：逐一處理內容，裡面撞名的項目再各自詢問。
    fn merge(&mut self, source: &Path, target: &Path, moving: bool) -> Outcome {
        let items = match fs::read_dir(source).and_then(|i| i.collect::<Result<Vec<_>>>()) {
            Ok(items) => items,
            Err(e) => return self.fail(source, e),
        };
        let mut complete = true;
        for item in items {
            let path = item.path();
            let target = target.join(item.file_name());
            // Finder 的顯示設定，保留目標原有的，不需要詢問
            if item.file_name() == ".DS_Store" && target.symlink_metadata().is_ok() {
                if moving {
                    let _ = fs::remove_file(&path);
                }
                continue;
            }
            complete &= match item.metadata() {
                Ok(meta) => self.place(&path, target, &meta, moving)?,
                Err(e) => self.fail(&path, e)?,
            };
        }
        // 只刪空資料夾，有略過的項目時原封不動
        if moving
            && complete
            && let Err(e) = fs::remove_dir(source)
        {
            return self.fail(source, e);
        }
        Ok(complete)
    }

    /// 搬到其他磁碟的最後一步：刪除已經複製好的來源（子項目排在資料夾前面）。
    fn remove_copied(&mut self, copied: Vec<Copied>) -> bool {
        let mut complete = true;
        for item in copied {
            let result = if item.is_dir {
                // 複製期間新增的檔案會讓資料夾不是空的，因此留下
                fs::remove_dir(&item.path)
            } else {
                match item.path.symlink_metadata() {
                    Ok(meta) if stamp(&meta) == item.stamp => fs::remove_file(&item.path),
                    Ok(_) => Err(Error::other(t("複製期間來源有變動，已保留來源"))),
                    Err(e) => Err(e),
                }
            };
            if let Err(error) = result {
                self.errors.push((item.path, error.to_string()));
                complete = false;
            }
        }
        complete
    }
}

/// 永久刪除。不跟隨符號連結，也不跨進掛載在裡面的其他磁碟。
pub fn remove(path: &Path, progress: &Progress, errors: &mut Vec<(PathBuf, String)>) -> Outcome {
    let root = match path.symlink_metadata() {
        Ok(meta) => meta.dev(),
        Err(e) => {
            errors.push((path.to_path_buf(), e.to_string()));
            return Ok(false);
        }
    };
    remove_on(path, root, progress, errors)
}

fn remove_on(
    path: &Path,
    root: u64,
    progress: &Progress,
    errors: &mut Vec<(PathBuf, String)>,
) -> Outcome {
    if progress.cancelled() {
        return Err(Cancelled);
    }
    progress.set_name(path);
    let result = (|| {
        let meta = path.symlink_metadata()?;
        if !meta.is_dir() {
            return fs::remove_file(path).map(|()| None);
        }
        if meta.dev() != root {
            return Err(Error::other(t("裡面掛載了其他磁碟，已略過")));
        }
        fs::read_dir(path)?.collect::<Result<Vec<_>>>().map(Some)
    })();
    let mut complete = true;
    let result = match result {
        Ok(None) => return Ok(true),
        Ok(Some(items)) => {
            for item in items {
                complete &= remove_on(&item.path(), root, progress, errors)?;
            }
            // 裡面有刪不掉的項目時，原因已經記下來了
            if !complete {
                return Ok(false);
            }
            fs::remove_dir(path)
        }
        Err(e) => Err(e),
    };
    if let Err(e) = result {
        errors.push((path.to_path_buf(), e.to_string()));
        return Ok(false);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// 每個測試自己的暫存資料夾，結束時刪除。
    struct Sandbox(PathBuf);

    impl Sandbox {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("mfm-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            for sub in ["from", "to", "trash"] {
                fs::create_dir_all(dir.join(sub)).unwrap();
            }
            Self(dir.canonicalize().unwrap())
        }

        fn write(&self, path: &str, text: &str) -> PathBuf {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, text).unwrap();
            path
        }

        fn read(&self, path: &str) -> String {
            fs::read_to_string(self.0.join(path)).unwrap()
        }

        fn names(&self, path: &str) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(self.0.join(path))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        /// 執行並回傳（錯誤, 詢問次數, 是否取消）。垃圾桶用沙盒裡的資料夾代替。
        fn run(&self, sources: &[PathBuf], moving: bool, answer: Answer) -> (usize, usize, bool) {
            let progress = Progress::default();
            let mut asked = 0;
            let trash = self.0.join("trash");
            let mut job = Job {
                progress: &progress,
                ask: &mut |_, _, _| {
                    asked += 1;
                    answer
                },
                trash: &|path| fs::rename(path, trash.join(path.file_name().unwrap())),
                errors: Vec::new(),
            };
            let cancelled = job.run(sources, &self.0.join("to"), moving).is_err();
            let errors = job.errors.len();
            (errors, asked, cancelled)
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn copies_a_tree_with_metadata() {
        let s = Sandbox::new("copy");
        let file = s.write("from/資料夾/內/a.txt", "內容");
        fs::File::open(&file)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
            .unwrap();
        symlink("內/a.txt", s.0.join("from/資料夾/link")).unwrap();
        assert_eq!(
            s.run(&[s.0.join("from/資料夾")], false, Answer::Stop),
            (0, 0, false)
        );
        assert_eq!(s.read("to/資料夾/內/a.txt"), "內容");
        let copied = s.0.join("to/資料夾/內/a.txt").metadata().unwrap();
        assert_eq!(copied.mtime(), 1_000_000);
        // 符號連結照原樣複製，不會變成檔案
        assert_eq!(
            fs::read_link(s.0.join("to/資料夾/link")).unwrap(),
            Path::new("內/a.txt")
        );
        assert!(file.exists());
        assert_eq!(s.names("to/資料夾/內"), ["a.txt"]);
    }

    #[test]
    fn never_overwrites_silently() {
        for moving in [false, true] {
            let s = Sandbox::new(&format!("skip-{moving}"));
            let file = s.write("from/a.txt", "新");
            s.write("to/a.txt", "舊");
            assert_eq!(
                s.run(std::slice::from_ref(&file), moving, Answer::Skip),
                (0, 1, false)
            );
            assert_eq!(s.read("to/a.txt"), "舊");
            assert!(file.exists());
            assert_eq!(
                s.run(std::slice::from_ref(&file), moving, Answer::Stop),
                (0, 1, true)
            );
            assert_eq!(s.read("to/a.txt"), "舊");
            // 保留兩者
            s.run(std::slice::from_ref(&file), moving, Answer::KeepBoth);
            assert_eq!(s.names("to"), ["a 2.txt", "a.txt"]);
            assert_eq!(s.read("to/a.txt"), "舊");
            assert_eq!(s.read("to/a 2.txt"), "新");
            assert_eq!(file.exists(), !moving);
        }
    }

    #[test]
    fn replaced_file_goes_to_trash() {
        for moving in [false, true] {
            let s = Sandbox::new(&format!("replace-{moving}"));
            let file = s.write("from/a.txt", "新");
            s.write("to/a.txt", "舊");
            s.run(std::slice::from_ref(&file), moving, Answer::Overwrite);
            assert_eq!(s.read("to/a.txt"), "新");
            assert_eq!(s.read("trash/a.txt"), "舊");
            assert_eq!(s.names("to"), ["a.txt"]);
            assert_eq!(file.exists(), !moving);
        }
    }

    #[test]
    fn merging_keeps_what_was_there() {
        let s = Sandbox::new("merge");
        s.write("from/d/new.txt", "新");
        s.write("from/d/sub/x.txt", "x");
        s.write("to/d/old.txt", "舊");
        s.write("to/d/sub/y.txt", "y");
        let source = s.0.join("from/d");
        // d 與 d/sub 各問一次
        assert_eq!(
            s.run(std::slice::from_ref(&source), true, Answer::Overwrite),
            (0, 2, false)
        );
        assert_eq!(s.names("to/d"), ["new.txt", "old.txt", "sub"]);
        assert_eq!(s.names("to/d/sub"), ["x.txt", "y.txt"]);
        assert!(!source.exists());
    }

    #[test]
    fn a_folder_never_replaces_a_file() {
        let s = Sandbox::new("mixed");
        s.write("from/a/x.txt", "x");
        s.write("to/a", "檔案");
        s.run(&[s.0.join("from/a")], true, Answer::Overwrite);
        assert_eq!(s.read("to/a"), "檔案");
        assert_eq!(s.read("from/a/x.txt"), "x");
    }

    #[test]
    fn copy_in_place_makes_a_duplicate() {
        let s = Sandbox::new("duplicate");
        let file = s.write("to/a.txt", "a");
        for _ in 0..2 {
            assert_eq!(
                s.run(std::slice::from_ref(&file), false, Answer::Stop),
                (0, 0, false)
            );
        }
        let suffix = t(" 拷貝");
        let mut expected = [
            "a.txt".to_owned(),
            format!("a{suffix}.txt"),
            format!("a{suffix} 2.txt"),
        ];
        expected.sort();
        assert_eq!(s.names("to"), expected);
        // 搬到原處等於沒有動作
        s.run(std::slice::from_ref(&file), true, Answer::Stop);
        assert_eq!(s.names("to").len(), 3);
    }

    #[test]
    fn refuses_to_enter_itself() {
        let s = Sandbox::new("self");
        let progress = Progress::default();
        symlink(s.0.join("to"), s.0.join("alias")).unwrap();
        let mut job = Job {
            progress: &progress,
            ask: &mut |_, _, _| Answer::Stop,
            trash: &|_| unreachable!(),
            errors: Vec::new(),
        };
        fs::create_dir(s.0.join("to/sub")).unwrap();
        for moving in [false, true] {
            // 透過符號連結也要認得出來
            job.run(&[s.0.join("to")], &s.0.join("alias/sub"), moving)
                .unwrap();
        }
        assert_eq!(job.errors.len(), 2);
        assert_eq!(s.names("to/sub").len(), 0);
    }

    #[test]
    fn cancelled_copy_leaves_nothing_behind() {
        let s = Sandbox::new("cancel");
        let file = s.write("from/a.txt", "a");
        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);
        let mut job = Job {
            progress: &progress,
            ask: &mut |_, _, _| Answer::Stop,
            trash: &|_| unreachable!(),
            errors: Vec::new(),
        };
        assert!(
            job.run(std::slice::from_ref(&file), &s.0.join("to"), true)
                .is_err()
        );
        assert!(file.exists());
        assert!(s.names("to").is_empty());
    }

    /// 跨磁碟搬移的最後一步：複製後又被改過的來源不能刪。
    #[test]
    fn changed_source_is_kept() {
        let s = Sandbox::new("changed");
        let file = s.write("from/d/a.txt", "a");
        let folder = s.0.join("from/d");
        let progress = Progress::default();
        let mut job = Job {
            progress: &progress,
            ask: &mut |_, _, _| Answer::Stop,
            trash: &|_| unreachable!(),
            errors: Vec::new(),
        };
        let mut copied = Vec::new();
        let meta = folder.symlink_metadata().unwrap();
        let done = job.copy(&folder, &s.0.join("to/d"), &meta, &mut copied);
        assert_eq!(done.unwrap(), Some(true));
        fs::write(&file, "改過了").unwrap();
        assert!(!job.remove_copied(copied));
        assert_eq!(s.read("from/d/a.txt"), "改過了");
        assert_eq!(s.read("to/d/a.txt"), "a");
    }

    #[test]
    fn locked_files_can_be_copied() {
        let s = Sandbox::new("locked");
        let file = s.write("from/a.txt", "a");
        let name = c_path(&file).unwrap();
        set_flags(&name, libc::UF_IMMUTABLE);
        let result = s.run(std::slice::from_ref(&file), false, Answer::Stop);
        set_flags(&name, 0);
        assert_eq!(result, (0, 0, false));
        assert_eq!(s.names("to"), ["a.txt"]);
        set_flags(&c_path(&s.0.join("to/a.txt")).unwrap(), 0);
    }

    #[test]
    fn rename_exclusive_refuses_existing() {
        let s = Sandbox::new("rename");
        let (a, b) = (s.write("from/a", "a"), s.write("from/b", "b"));
        let error = rename_exclusive(&a, &b).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        assert_eq!(s.read("from/b"), "b");
    }

    #[test]
    fn remove_does_not_follow_links() {
        let s = Sandbox::new("remove");
        s.write("to/keep.txt", "k");
        s.write("from/d/a.txt", "a");
        symlink(s.0.join("to"), s.0.join("from/d/link")).unwrap();
        let mut errors = Vec::new();
        let done = remove(&s.0.join("from/d"), &Progress::default(), &mut errors);
        assert!(done.unwrap() && errors.is_empty());
        assert_eq!(s.read("to/keep.txt"), "k");
        assert!(s.names("from").is_empty());
    }
}
