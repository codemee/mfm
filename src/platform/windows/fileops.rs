//! 用 `IFileOperation` 做複製、搬移、刪除與重新命名：系統進度框、衝突詢問、
//! 資源回收筒與復原都和檔案總管一致。每個操作在自己的執行緒上執行。

use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, IBindCtx};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::UI::Shell::{
    FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_RENAMEONCOLLISION, FOF_WANTNUKEWARNING,
    FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
    IFileOperationProgressSink, IShellItem, SHCreateItemFromParsingName,
};
use windows::core::{PCWSTR, Result};

use super::wide;

type Done = Box<dyn FnOnce() + Send>;

fn item(path: &Path) -> Result<IShellItem> {
    let name = wide(path);
    unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None::<&IBindCtx>) }
}

/// 建立操作、加入項目、執行。呼叫端必須已初始化 COM。
fn perform(
    flags: FILEOPERATION_FLAGS,
    add: impl FnOnce(&IFileOperation) -> Result<()>,
) -> Result<()> {
    unsafe {
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        operation.SetOperationFlags(flags)?;
        add(&operation)?;
        operation.PerformOperations()
    }
}

fn spawn(work: impl FnOnce() -> Result<()> + Send + 'static, done: Done) {
    std::thread::spawn(move || {
        let com = unsafe { OleInitialize(None) };
        // 使用者取消或失敗時，系統已經顯示過訊息
        let _ = work();
        if com.is_ok() {
            unsafe { OleUninitialize() };
        }
        done();
    });
}

pub fn delete(paths: Vec<PathBuf>, permanent: bool, done: Done) {
    let flags = if permanent {
        FOF_WANTNUKEWARNING
    } else {
        FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD | FOF_WANTNUKEWARNING
    };
    spawn(
        move || {
            perform(flags, |operation| {
                for path in &paths {
                    unsafe {
                        operation.DeleteItem(&item(path)?, None::<&IFileOperationProgressSink>)?;
                    }
                }
                Ok(())
            })
        },
        done,
    );
}

fn copy_or_move(
    paths: &[PathBuf],
    folder: &Path,
    moving: bool,
    extra: FILEOPERATION_FLAGS,
) -> Result<()> {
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

fn rename_item(path: &Path, name: &str, extra: FILEOPERATION_FLAGS) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use windows::Win32::UI::Shell::FOF_NO_UI;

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
        copy_or_move(std::slice::from_ref(&file), &dir, false, FOF_NO_UI).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        copy_or_move(std::slice::from_ref(&file), &sub, true, FOF_NO_UI).unwrap();
        assert!(!file.exists() && sub.join("a.txt").exists());
        rename_item(&sub.join("a.txt"), "中文.txt", FOF_NO_UI).unwrap();
        assert!(sub.join("中文.txt").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
