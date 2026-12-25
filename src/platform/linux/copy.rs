//! 複製單一檔案，以及不覆蓋的改名。

use std::ffi::{CStr, CString};
use std::fs::{self, File, FileTimes, Metadata, OpenOptions, Permissions};
use std::io::{Error, ErrorKind, Read, Result};
use std::os::fd::{AsRawFd, IntoRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::Path;
use std::sync::atomic::Ordering;

use crate::i18n::t;
use crate::platform::transfer::Progress;

const CHUNK: usize = 1024 * 1024;

fn c_path(path: &Path) -> Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| Error::from(ErrorKind::InvalidInput))
}

/// 改名；目標已經存在時失敗，不會覆蓋。
pub fn rename_exclusive(from: &Path, to: &Path) -> Result<()> {
    let (source, target) = (c_path(from)?, c_path(to)?);
    // SAFETY: 兩個路徑都是有效的 C 字串
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            target.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        return Ok(());
    }
    let error = Error::last_os_error();
    // 檔案系統（部分網路磁碟、FUSE）不支援時，自己先檢查
    if matches!(
        error.raw_os_error(),
        Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
    ) {
        if to.symlink_metadata().is_ok() {
            return Err(ErrorKind::AlreadyExists.into());
        }
        return fs::rename(from, to);
    }
    Err(error)
}

/// 連同權限、時間、延伸屬性複製一個檔案或符號連結；目標必須不存在。
pub fn copy_data(source: &Path, target: &Path, progress: &Progress) -> Result<()> {
    if source.symlink_metadata()?.is_symlink() {
        return symlink(fs::read_link(source)?, target);
    }
    // 檢查之後才被換成符號連結或具名管線時，不跟隨、也不會卡住
    let mut from = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(source)?;
    let meta = from.metadata()?;
    if !meta.is_file() {
        return Err(Error::other(t("不支援這種特殊檔案")));
    }
    // 內容寫完、套用原本的權限之前，只有自己能讀
    let to = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(target)?;
    // SAFETY: 兩個檔案都開著；檔案系統（btrfs、XFS）支援時共用區塊，不必搬資料
    let cloned = unsafe { libc::ioctl(to.as_raw_fd(), libc::FICLONE, from.as_raw_fd()) } == 0;
    if !cloned {
        copy_contents(&mut from, &to, &meta, progress)?;
    }
    copy_attributes(&from, &to, &meta);
    close(to)
}

fn copy_contents(from: &mut File, to: &File, meta: &Metadata, progress: &Progress) -> Result<()> {
    let base = progress.done.load(Ordering::Relaxed);
    // 虛擬磁碟等稀疏檔案：全是 0 的區塊不寫入，才不會佔滿目標磁碟
    let sparse = meta.blocks() * 512 < meta.len();
    let mut buffer = vec![0; CHUNK];
    let mut offset = 0;
    loop {
        if progress.cancelled() {
            return Err(ErrorKind::Interrupted.into());
        }
        let count = match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let data = &buffer[..count];
        if !sparse || data.iter().any(|&byte| byte != 0) {
            to.write_all_at(data, offset)?;
        }
        offset += count as u64;
        progress.done.store(base + offset, Ordering::Relaxed);
    }
    // 結尾是沒有寫入的 0 時，檔案長度要自己補上
    if sparse {
        to.set_len(offset)?;
    }
    Ok(())
}

/// 網路磁碟可能到關閉時才回報空間不足；搬移會接著刪除來源，不能忽略。
fn close(file: File) -> Result<()> {
    // SAFETY: 擁有權已經交出來，只會關閉一次
    if unsafe { libc::close(file.into_raw_fd()) } == 0 {
        Ok(())
    } else {
        Err(Error::last_os_error())
    }
}

/// 把資料夾的權限、時間與延伸屬性套用到複製出來的資料夾。
pub fn copy_metadata(source: &Path, target: &Path) -> Result<()> {
    let (from, to) = (File::open(source)?, File::open(target)?);
    copy_attributes(&from, &to, &from.metadata()?);
    Ok(())
}

/// 盡量保留屬性。FAT、exFAT 等檔案系統存不下，內容完整就算複製成功。
fn copy_attributes(from: &File, to: &File, meta: &Metadata) {
    // 改成唯讀之後就不能再寫入 `user.*`
    copy_xattrs(from, to, |name| name.starts_with(b"user."));
    // 檔案變成自己的，不沿用 setuid、setgid；資料夾的 setgid 由上層資料夾決定
    let kept = if meta.is_dir() {
        to.metadata().map_or(0, |m| m.mode() & 0o2000) | (meta.mode() & 0o1777)
    } else {
        meta.mode() & 0o777
    };
    let _ = to.set_permissions(Permissions::from_mode(kept));
    copy_xattrs(from, to, |name| name.starts_with(b"system.posix_acl_"));
    let mut times = FileTimes::new();
    if let Ok(modified) = meta.modified() {
        times = times.set_modified(modified);
    }
    if let Ok(accessed) = meta.accessed() {
        times = times.set_accessed(accessed);
    }
    let _ = to.set_times(times);
}

fn copy_xattrs(from: &File, to: &File, wanted: impl Fn(&[u8]) -> bool) {
    let (from, to) = (from.as_raw_fd(), to.as_raw_fd());
    // SAFETY: 先以長度 0 查詢大小，再用足夠的緩衝區讀取
    let names = read_sized(|buffer, size| unsafe { libc::flistxattr(from, buffer.cast(), size) });
    for name in names.split_inclusive(|&byte| byte == 0) {
        let Ok(c_name) = CStr::from_bytes_with_nul(name) else {
            continue;
        };
        if !wanted(c_name.to_bytes()) {
            continue;
        }
        let value = read_sized(|buffer, size| unsafe {
            libc::fgetxattr(from, c_name.as_ptr(), buffer.cast(), size)
        });
        // SAFETY: `value` 在呼叫期間有效
        unsafe { libc::fsetxattr(to, c_name.as_ptr(), value.as_ptr().cast(), value.len(), 0) };
    }
}

/// 先問大小再讀取；失敗時當成沒有資料。
fn read_sized(read: impl Fn(*mut u8, usize) -> libc::ssize_t) -> Vec<u8> {
    let Ok(size @ 1..) = usize::try_from(read(std::ptr::null_mut(), 0)) else {
        return Vec::new();
    };
    let mut buffer = vec![0; size];
    let read = usize::try_from(read(buffer.as_mut_ptr(), size)).unwrap_or(0);
    buffer.truncate(read);
    buffer
}

/// 就位。Linux 沒有一般使用者能設定的鎖定旗標，直接改名。
pub fn settle(from: &Path, to: &Path, rename: impl Fn(&Path, &Path) -> Result<()>) -> Result<()> {
    rename(from, to)
}

/// 刪掉自己建立的暫存檔。
pub fn discard(path: &Path) {
    let _ = fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mfm-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn keeps_content_and_permissions() {
        let dir = sandbox("content");
        let (a, b) = (dir.join("a"), dir.join("b"));
        // 超過一個區塊，而且不是區塊大小的倍數
        let data: Vec<u8> = (0..CHUNK * 2 + 123).map(|i| (i % 251) as u8).collect();
        fs::write(&a, &data).unwrap();
        fs::set_permissions(&a, Permissions::from_mode(0o4540)).unwrap();
        copy_data(&a, &b, &Progress::default()).unwrap();
        assert!(fs::read(&b).unwrap() == data);
        assert_eq!(b.metadata().unwrap().mode() & 0o7777, 0o540);
        assert_eq!(
            a.metadata().unwrap().modified().unwrap(),
            b.metadata().unwrap().modified().unwrap()
        );
        // 目標存在時不能寫進去
        let error = copy_data(&a, &b, &Progress::default()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sparse_files_stay_sparse() {
        let dir = sandbox("sparse");
        let (a, b) = (dir.join("a"), dir.join("b"));
        let size = 64 * CHUNK as u64;
        let file = File::create(&a).unwrap();
        file.set_len(size).unwrap();
        file.write_all_at(b"middle", size / 2).unwrap();
        copy_data(&a, &b, &Progress::default()).unwrap();
        assert!(fs::read(&a).unwrap() == fs::read(&b).unwrap());
        assert!(b.metadata().unwrap().blocks() * 512 < size / 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_user_attributes_of_read_only_files() {
        let dir = sandbox("xattr");
        let (a, b) = (dir.join("a"), dir.join("b"));
        fs::write(&a, "a").unwrap();
        let name = c"user.mfm";
        let set = |file: &File| unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                name.as_ptr(),
                c"value".as_ptr().cast(),
                5,
                0,
            )
        };
        // 暫存資料夾的檔案系統不支援延伸屬性時略過
        if set(&File::open(&a).unwrap()) == 0 {
            fs::set_permissions(&a, Permissions::from_mode(0o444)).unwrap();
            copy_data(&a, &b, &Progress::default()).unwrap();
            let file = File::open(&b).unwrap();
            let value = read_sized(|buffer, size| unsafe {
                libc::fgetxattr(file.as_raw_fd(), name.as_ptr(), buffer.cast(), size)
            });
            assert_eq!(value, b"value");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
