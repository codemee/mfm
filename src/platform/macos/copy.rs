//! 用 `copyfile` 複製單一檔案，以及不覆蓋的改名。

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs;
use std::io::{Error, ErrorKind, Result};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::Ordering;

use super::transfer::Progress;

pub fn c_path(path: &Path) -> Result<CString> {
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
pub fn copy_data(source: &Path, target: &Path, progress: &Progress) -> Result<()> {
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

pub fn copy_metadata(source: &Path, target: &Path) -> Result<()> {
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

pub fn set_flags(path: &CStr, flags: u32) {
    unsafe {
        libc::lchflags(path.as_ptr(), flags);
    }
}

/// 就位。鎖定的檔案不能改名，先解鎖、完成後再鎖回去。
pub fn settle(from: &Path, to: &Path, rename: impl Fn(&Path, &Path) -> Result<()>) -> Result<()> {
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
pub fn discard(path: &Path) {
    if let Ok(name) = c_path(path) {
        set_flags(&name, 0);
    }
    let _ = fs::remove_file(path);
}
