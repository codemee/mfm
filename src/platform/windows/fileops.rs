//! 用 `IFileOperation` 做複製、搬移、刪除與重新命名：系統進度框、衝突詢問與
//! 資源回收筒都和檔案總管一致。每個操作在自己的執行緒上執行。
//!
//! 復原由 mfm 自己處理：系統沒有公開的方式可以執行檔案總管的復原，所以操作時用
//! [`Recorder`] 記下每個項目的新位置。

use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, MOVE_FILE_FLAGS, MoveFileExW};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, IBindCtx};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_RENAMEONCOLLISION, FOF_WANTNUKEWARNING,
    FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
    SHCreateItemFromParsingName, SHEmptyRecycleBinW, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_OK, MB_YESNO, MESSAGEBOX_RESULT, MESSAGEBOX_STYLE,
    MessageBoxW,
};
use windows::core::{HRESULT, HSTRING, PCWSTR, Ref, Result, implement};

use super::recyclebin::info_path;
use super::wide;
use crate::i18n::{fill, t};
use crate::platform::undo::{self, Step};

type Done = Box<dyn FnOnce() + Send>;

fn item(path: &Path) -> Result<IShellItem> {
    let name = wide(path);
    unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None::<&IBindCtx>) }
}

pub(super) fn path_of(item: &IShellItem) -> Option<PathBuf> {
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = PathBuf::from(OsString::from_wide(name.as_wide()));
        CoTaskMemFree(Some(name.0.cast_const().cast()));
        Some(path)
    }
}

#[derive(Default)]
struct Log {
    steps: Vec<Step>,
    /// 操作之前目標位置就有的項目：之後會被取代或合併，不是新產生的。
    existing: HashSet<PathBuf>,
}

/// 接收系統回報的每個項目，記成復原用的步驟。
#[implement(IFileOperationProgressSink)]
struct Recorder(Rc<RefCell<Log>>);

impl Recorder {
    fn before(&self, item: &Ref<IShellItem>, folder: &Ref<IShellItem>, name: &PCWSTR) {
        let target = || {
            let folder = path_of(folder.as_ref()?)?;
            // 沒有指定新名稱時沿用原來的
            let name = if name.is_null() || unsafe { name.as_wide() }.is_empty() {
                path_of(item.as_ref()?)?.file_name()?.to_os_string()
            } else {
                OsString::from_wide(unsafe { name.as_wide() })
            };
            Some(folder.join(name))
        };
        if let Some(target) = target()
            && target.symlink_metadata().is_ok()
        {
            self.0.borrow_mut().existing.insert(target);
        }
    }

    fn after(
        &self,
        result: HRESULT,
        item: &Ref<IShellItem>,
        created: &Ref<IShellItem>,
        step: impl FnOnce(&Log, PathBuf, PathBuf) -> Option<Step>,
    ) {
        if result.is_err() {
            return;
        }
        let from = item.as_ref().and_then(path_of);
        let to = created.as_ref().and_then(path_of);
        if let (Some(from), Some(to)) = (from, to) {
            let mut log = self.0.borrow_mut();
            let step = step(&log, from, to);
            log.steps.extend(step);
        }
    }
}

impl IFileOperationProgressSink_Impl for Recorder_Impl {
    fn StartOperations(&self) -> Result<()> {
        Ok(())
    }

    fn FinishOperations(&self, _result: HRESULT) -> Result<()> {
        Ok(())
    }

    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn PostRenameItem(
        &self,
        _flags: u32,
        item: Ref<IShellItem>,
        _name: &PCWSTR,
        result: HRESULT,
        created: Ref<IShellItem>,
    ) -> Result<()> {
        self.after(result, &item, &created, |_, from, to| {
            Some(Step::Moved { from, to })
        });
        Ok(())
    }

    fn PreMoveItem(
        &self,
        _flags: u32,
        item: Ref<IShellItem>,
        folder: Ref<IShellItem>,
        name: &PCWSTR,
    ) -> Result<()> {
        self.before(&item, &folder, name);
        Ok(())
    }

    fn PostMoveItem(
        &self,
        _flags: u32,
        item: Ref<IShellItem>,
        _folder: Ref<IShellItem>,
        _name: &PCWSTR,
        result: HRESULT,
        created: Ref<IShellItem>,
    ) -> Result<()> {
        self.after(result, &item, &created, |log, from, to| {
            // 併入原有的資料夾：只搬回裡面的項目，原有的內容留著
            let merged = log.existing.contains(&to) && to.is_dir();
            (!merged).then_some(Step::Moved { from, to })
        });
        Ok(())
    }

    fn PreCopyItem(
        &self,
        _flags: u32,
        item: Ref<IShellItem>,
        folder: Ref<IShellItem>,
        name: &PCWSTR,
    ) -> Result<()> {
        self.before(&item, &folder, name);
        Ok(())
    }

    fn PostCopyItem(
        &self,
        _flags: u32,
        item: Ref<IShellItem>,
        _folder: Ref<IShellItem>,
        _name: &PCWSTR,
        result: HRESULT,
        created: Ref<IShellItem>,
    ) -> Result<()> {
        self.after(result, &item, &created, |log, _, to| {
            // 被取代的舊檔救不回來，復原時留著新的，才不會兩個都不見
            (!log.existing.contains(&to)).then_some(Step::Created(to))
        });
        Ok(())
    }

    fn PreDeleteItem(&self, _: u32, _: Ref<IShellItem>) -> Result<()> {
        Ok(())
    }

    fn PostDeleteItem(
        &self,
        _flags: u32,
        item: Ref<IShellItem>,
        result: HRESULT,
        created: Ref<IShellItem>,
    ) -> Result<()> {
        // 永久刪除時沒有新位置，不會記下來
        self.after(result, &item, &created, |_, from, bin| {
            Some(Step::Trashed { from, bin })
        });
        Ok(())
    }

    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Result<()> {
        Ok(())
    }

    fn PostNewItem(
        &self,
        _flags: u32,
        _folder: Ref<IShellItem>,
        _name: &PCWSTR,
        _template: &PCWSTR,
        _attributes: u32,
        _result: HRESULT,
        _created: Ref<IShellItem>,
    ) -> Result<()> {
        Ok(())
    }

    fn UpdateProgress(&self, _total: u32, _done: u32) -> Result<()> {
        Ok(())
    }

    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }

    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }

    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
}

/// 建立操作、加入項目、執行，回傳完成的步驟；中途取消時是已經完成的部分。
/// 呼叫端必須已初始化 COM。
fn perform(
    flags: FILEOPERATION_FLAGS,
    add: impl FnOnce(&IFileOperation) -> Result<()>,
) -> (Result<()>, Vec<Step>) {
    let log = Rc::new(RefCell::new(Log::default()));
    let sink: IFileOperationProgressSink = Recorder(log.clone()).into();
    let result = (|| unsafe {
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        operation.SetOperationFlags(flags)?;
        add(&operation)?;
        let cookie = operation.Advise(&sink)?;
        let result = operation.PerformOperations();
        let _ = operation.Unadvise(cookie);
        result
    })();
    let steps = std::mem::take(&mut log.borrow_mut().steps);
    (result, undo::tidy(steps))
}

/// 執行並記下步驟，供之後復原。
fn spawn(work: impl FnOnce() -> (Result<()>, Vec<Step>) + Send + 'static, done: Done) {
    spawn_with_com(
        move || {
            // 使用者取消或失敗時，系統已經顯示過訊息
            let (_, steps) = work();
            undo::record(steps);
        },
        done,
    );
}

fn spawn_with_com(work: impl FnOnce() + Send + 'static, done: Done) {
    std::thread::spawn(move || {
        let com = unsafe { OleInitialize(None) };
        work();
        if com.is_ok() {
            unsafe { OleUninitialize() };
        }
        done();
    });
}

/// 移到資源回收筒；磁碟沒有回收筒時，系統會先確認是否永久刪除。
const RECYCLE: FILEOPERATION_FLAGS =
    FILEOPERATION_FLAGS(FOF_ALLOWUNDO.0 | FOFX_RECYCLEONDELETE.0 | FOF_WANTNUKEWARNING.0);

fn delete_items(paths: &[PathBuf], flags: FILEOPERATION_FLAGS) -> (Result<()>, Vec<Step>) {
    perform(flags, |operation| {
        for path in paths {
            unsafe {
                operation.DeleteItem(&item(path)?, None::<&IFileOperationProgressSink>)?;
            }
        }
        Ok(())
    })
}

pub fn delete(paths: Vec<PathBuf>, permanent: bool, done: Done) {
    let flags = if permanent {
        FOF_WANTNUKEWARNING
    } else {
        RECYCLE | FOFX_ADDUNDORECORD
    };
    spawn(move || delete_items(&paths, flags), done);
}

fn copy_or_move(
    paths: &[PathBuf],
    folder: &Path,
    moving: bool,
    extra: FILEOPERATION_FLAGS,
) -> (Result<()>, Vec<Step>) {
    let mut flags = FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | extra;
    // 複製到原本的資料夾時自動改名，而不是詢問是否覆蓋自己
    if !moving && paths.iter().all(|p| p.parent() == Some(folder)) {
        flags |= FOF_RENAMEONCOLLISION;
    }
    perform(flags, |operation| {
        let target = item(folder)?;
        for path in paths {
            let source = item(path)?;
            unsafe {
                if moving {
                    operation.MoveItem(
                        &source,
                        &target,
                        PCWSTR::null(),
                        None::<&IFileOperationProgressSink>,
                    )?;
                } else {
                    operation.CopyItem(
                        &source,
                        &target,
                        PCWSTR::null(),
                        None::<&IFileOperationProgressSink>,
                    )?;
                }
            }
        }
        Ok(())
    })
}

pub fn transfer(paths: Vec<PathBuf>, folder: PathBuf, moving: bool, done: Done) {
    spawn(
        move || copy_or_move(&paths, &folder, moving, FILEOPERATION_FLAGS(0)),
        done,
    );
}

fn rename_item(path: &Path, name: &str, extra: FILEOPERATION_FLAGS) -> (Result<()>, Vec<Step>) {
    let name: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    perform(
        FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | extra,
        |operation| unsafe {
            operation.RenameItem(
                &item(path)?,
                PCWSTR(name.as_ptr()),
                None::<&IFileOperationProgressSink>,
            )
        },
    )
}

pub fn rename(path: PathBuf, name: String, done: Done) {
    spawn(
        move || rename_item(&path, &name, FILEOPERATION_FLAGS(0)),
        done,
    );
}

/// 復原最近一次檔案操作。
pub fn undo(done: Done) {
    let work = || {
        undo::latest(|steps| report("有些項目無法復原", revert(steps, FILEOPERATION_FLAGS(0))));
    };
    spawn_with_com(work, done);
}

fn message(title: &str, text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe {
        MessageBoxW(
            Some(super::main_window()),
            &HSTRING::from(text),
            &HSTRING::from(title),
            style | MB_ICONWARNING,
        )
    }
}

/// 列出失敗的項目與原因；沒有失敗時不顯示。
fn report(title: &'static str, failed: Vec<(PathBuf, String)>) {
    if failed.is_empty() {
        return;
    }
    // 項目很多時只列出前幾個，視窗才不會超出螢幕
    let mut lines: Vec<String> = failed
        .iter()
        .take(10)
        .map(|(path, reason)| format!("{}\n{reason}", path.display()))
        .collect();
    if failed.len() > lines.len() {
        lines.push("…".to_owned());
    }
    message(t(title), &lines.join("\n\n"), MB_OK);
}

/// 把資源回收筒裡的項目放回去；每一項是（在回收筒裡的位置, 原本的位置）。
pub fn restore(items: Vec<(PathBuf, PathBuf)>, done: Done) {
    let work = move || {
        let mut failed = Vec::new();
        let mut steps = Vec::new();
        for (bin, from) in items {
            match put_back(&bin, &from) {
                Ok(()) => steps.push(Step::Created(from)),
                Err(error) => failed.push((from, error.to_string())),
            }
        }
        undo::forget_missing();
        undo::record(steps);
        report("有些項目無法還原", failed);
    };
    spawn_with_com(work, done);
}

/// 永久刪除資源回收筒裡的項目；每一項是（在回收筒裡的位置, 原本的名稱）。
pub fn purge(items: Vec<(PathBuf, String)>, done: Done) {
    let work = move || {
        let summary = match items.as_slice() {
            [(_, name)] => fill("「{name}」", &[("name", name.clone())]),
            _ => fill("{count} 個項目", &[("count", items.len().to_string())]),
        };
        let question = fill("要永久刪除{items}嗎？", &[("items", summary)]);
        let text = format!("{question}\n{}", t("這個動作無法復原。"));
        let answer = message(t("永久刪除"), &text, MB_YESNO | MB_DEFBUTTON2);
        if answer == IDYES {
            report("有些項目無法刪除", purge_items(items));
        }
    };
    spawn_with_com(work, done);
}

fn purge_items(items: Vec<(PathBuf, String)>) -> Vec<(PathBuf, String)> {
    let mut failed = Vec::new();
    for (bin, name) in items {
        // Shell 認不得回收筒裡的路徑，直接刪除
        let removed = bin.symlink_metadata().and_then(|meta| {
            if meta.is_dir() {
                std::fs::remove_dir_all(&bin)
            } else if meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
                // 指向資料夾的連結，只刪連結本身
                std::fs::remove_dir(&bin)
            } else {
                std::fs::remove_file(&bin)
            }
        });
        match removed {
            Ok(()) => {
                if let Some(info) = info_path(&bin) {
                    let _ = std::fs::remove_file(info);
                }
            }
            Err(error) => failed.push((name.into(), error.to_string())),
        }
    }
    undo::forget_missing();
    failed
}

/// 清空所有磁碟的資源回收筒，確認與進度由系統顯示。
pub fn empty_trash(done: Done) {
    let work = || {
        // 使用者取消或已經是空的也會回報錯誤，系統自己會顯示訊息
        let _ = unsafe { SHEmptyRecycleBinW(Some(super::main_window()), PCWSTR::null(), 0) };
        undo::forget_missing();
    };
    spawn_with_com(work, done);
}

/// 倒著還原每個步驟，回傳無法處理的項目與原因。
fn revert(steps: Vec<Step>, extra: FILEOPERATION_FLAGS) -> Vec<(PathBuf, String)> {
    let mut failed = Vec::new();
    let mut remaining = Vec::new();
    for step in steps.into_iter().rev() {
        // 從回收筒放回去只是同一個磁碟裡的改名；檔案系統的路徑交給 Shell 反而認不得
        if let Step::Trashed { from, bin } = step {
            if let Err(error) = put_back(&bin, &from) {
                failed.push((from, error.to_string()));
            }
        } else {
            remaining.push(step);
        }
    }
    if remaining.is_empty() {
        return failed;
    }
    // 搬回去與刪除副本交給系統，才有進度框、同名詢問與權限提示，錯誤也由系統顯示
    let _ = perform(RECYCLE | extra, |operation| {
        for step in &remaining {
            let (path, added) = match step {
                Step::Moved { from, to } => (from, move_back(operation, to, from)),
                Step::Created(path) => (
                    path,
                    item(path).and_then(|item| unsafe {
                        operation.DeleteItem(&item, None::<&IFileOperationProgressSink>)
                    }),
                ),
                Step::Trashed { .. } => continue,
            };
            // 一個項目不見了，其他的還是要復原
            if let Err(error) = added {
                failed.push((path.clone(), error.message()));
            }
        }
        Ok(())
    });
    failed
}

fn move_back(operation: &IFileOperation, now: &Path, origin: &Path) -> Result<()> {
    let (Some(folder), Some(name)) = (origin.parent(), origin.file_name()) else {
        return Err(windows::core::Error::empty());
    };
    let source = item(now)?;
    let name = wide(Path::new(name));
    let name = PCWSTR(name.as_ptr());
    let sink = None::<&IFileOperationProgressSink>;
    unsafe {
        if now.parent() == Some(folder) {
            return operation.RenameItem(&source, name, sink);
        }
        // 合併資料夾之後，原本的資料夾已經刪除
        std::fs::create_dir_all(folder)?;
        operation.MoveItem(&source, &item(folder)?, name, sink)
    }
}

/// 把資源回收筒裡的 `$R…` 放回原處；原處有同名項目時失敗，不會覆蓋。
fn put_back(bin: &Path, origin: &Path) -> io::Result<()> {
    if let Some(folder) = origin.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let (source, target) = (wide(bin), wide(origin));
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(target.as_ptr()),
            MOVE_FILE_FLAGS(0),
        )
    }
    .map_err(io::Error::from)?;
    // 項目放回去之後，紀錄就沒有用了
    if let Some(info) = info_path(bin) {
        let _ = std::fs::remove_file(info);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Shell::{FOF_NO_UI, FOF_NOCONFIRMATION};

    use super::*;

    #[test]
    fn copy_move_and_rename() {
        let dir = std::env::temp_dir().join(format!("mfm-ops-{}", std::process::id()));
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "a").unwrap();
        unsafe {
            let _ = OleInitialize(None);
        }
        // 複製到同一個資料夾：保留原檔並產生改名的副本
        copy_or_move(std::slice::from_ref(&file), &dir, false, FOF_NO_UI)
            .0
            .unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        copy_or_move(std::slice::from_ref(&file), &sub, true, FOF_NO_UI)
            .0
            .unwrap();
        assert!(!file.exists() && sub.join("a.txt").exists());
        rename_item(&sub.join("a.txt"), "中文.txt", FOF_NO_UI)
            .0
            .unwrap();
        assert!(sub.join("中文.txt").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 資料夾裡所有檔案的相對路徑與內容。
    fn tree(dir: &Path) -> Vec<(PathBuf, String)> {
        let mut found = Vec::new();
        let mut queue = vec![dir.to_path_buf()];
        while let Some(folder) = queue.pop() {
            for item in std::fs::read_dir(folder).unwrap() {
                let path = item.unwrap().path();
                if path.is_dir() {
                    queue.push(path);
                } else {
                    let text = std::fs::read_to_string(&path).unwrap();
                    found.push((path.strip_prefix(dir).unwrap().to_path_buf(), text));
                }
            }
        }
        found.sort();
        found
    }

    /// 測試用的資料夾：`from` 要搬到 `to`，其中 `d` 會合併。
    /// Shell 不接受用 `/` 分隔的路徑，交給它的路徑要寫成 `\`。
    fn sandbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mfm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (path, text) in [
            ("from/only.txt", "o"),
            ("from/whole/1.txt", "1"),
            ("from/whole/sub/2.txt", "2"),
            ("from/d/x.txt", "x"),
            ("from/d/sub/y.txt", "y"),
            ("to/d/z.txt", "z"),
            ("to/d/sub/w.txt", "w"),
        ] {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        unsafe {
            let _ = OleInitialize(None);
        }
        dir
    }

    #[test]
    fn undo_restores_moves_and_copies() {
        for moving in [false, true] {
            let dir = sandbox(&format!("undo-{moving}"));
            let before = tree(&dir);
            let sources = ["only.txt", "whole", "d"].map(|n| dir.join("from").join(n));
            let (result, steps) = copy_or_move(&sources, &dir.join("to"), moving, FOF_NO_UI);
            result.unwrap();
            assert!(dir.join("to/d/sub/y.txt").exists());
            assert_eq!(dir.join("from/d/x.txt").exists(), !moving);
            let failed = revert(steps.clone(), FOF_NO_UI);
            assert!(failed.is_empty(), "{failed:?}");
            assert_eq!(tree(&dir), before, "{moving} {steps:#?}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// 取代之後舊檔救不回來：復原複製時要留著新檔，復原搬移時新檔回到原處。
    #[test]
    fn undo_after_replacing() {
        for moving in [false, true] {
            let dir = sandbox(&format!("undo-replace-{moving}"));
            let (file, target) = (dir.join(r"from\only.txt"), dir.join(r"to\only.txt"));
            std::fs::write(&target, "舊").unwrap();
            let paths = std::slice::from_ref(&file);
            let (result, steps) = copy_or_move(paths, &dir.join("to"), moving, FOF_NO_UI);
            result.unwrap();
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "o");
            assert!(revert(steps, FOF_NO_UI).is_empty());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "o");
            assert_eq!(target.exists(), !moving);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn undo_restores_names_and_duplicates() {
        let dir = sandbox("undo-rename");
        let before = tree(&dir);
        let file = dir.join(r"from\only.txt");
        for name in ["中文.txt", "ONLY.txt"] {
            let (result, steps) = rename_item(&file, name, FOF_NO_UI);
            result.unwrap();
            assert_ne!(tree(&dir), before);
            assert!(revert(steps, FOF_NO_UI).is_empty());
            assert_eq!(tree(&dir), before);
        }
        // 複製到同一個資料夾
        let paths = std::slice::from_ref(&file);
        let (result, steps) = copy_or_move(paths, &dir.join("from"), false, FOF_NO_UI);
        result.unwrap();
        assert_eq!(tree(&dir).len(), before.len() + 1);
        assert!(revert(steps, FOF_NO_UI).is_empty());
        assert_eq!(tree(&dir), before);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undo_restores_recycled_items() {
        let dir = sandbox("undo-delete");
        let before = tree(&dir);
        let paths = [dir.join(r"from\only.txt"), dir.join(r"from\whole")];
        let quiet = RECYCLE | FOF_NO_UI | FOF_NOCONFIRMATION;
        let (result, steps) = delete_items(&paths, quiet);
        result.unwrap();
        assert!(!paths[0].exists() && !paths[1].exists());
        assert_eq!(steps.len(), 2, "{steps:#?}");
        // 原處已經有同名項目時不覆蓋
        std::fs::write(&paths[0], "後來的").unwrap();
        assert_eq!(revert(steps[..1].to_vec(), FOF_NO_UI).len(), 1);
        assert_eq!(std::fs::read_to_string(&paths[0]).unwrap(), "後來的");
        std::fs::remove_file(&paths[0]).unwrap();
        assert!(revert(steps, FOF_NO_UI).is_empty());
        assert_eq!(tree(&dir), before);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 真正的資源回收筒：列得出原本的位置，永久刪除後連紀錄都不留。
    #[test]
    fn lists_and_purges_recycled_items() {
        let dir = sandbox("purge");
        let paths = [dir.join(r"from\only.txt"), dir.join(r"from\whole")];
        let quiet = RECYCLE | FOF_NO_UI | FOF_NOCONFIRMATION;
        let (result, steps) = delete_items(&paths, quiet);
        result.unwrap();
        // 暫存資料夾可能是短檔名，和系統記錄的寫法不同
        let mut bins = Vec::new();
        let items = super::super::trash_items().unwrap();
        for step in steps {
            let Step::Trashed { from, bin } = step else {
                panic!("{step:?}");
            };
            let item = items.iter().find(|i| i.bin == bin).unwrap();
            let origin = item.from.as_ref().unwrap();
            assert_eq!(origin.file_name(), from.file_name());
            assert_eq!(item.name, from.file_name().unwrap().to_str().unwrap());
            let age = item.deleted.unwrap().elapsed().unwrap_or_default();
            assert!(age.as_secs() < 60, "{age:?}");
            bins.push((bin, item.name.clone()));
        }
        assert_eq!(bins.len(), 2);
        assert!(super::super::trash_has_items());
        assert!(purge_items(bins.clone()).is_empty());
        for (bin, _) in bins {
            assert!(!bin.exists() && !info_path(&bin).unwrap().exists());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
