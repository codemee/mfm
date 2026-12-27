//! 掛載的磁碟，以及和「檔案」側邊欄相同的常用資料夾。

use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use super::xdg::uri_path;
use crate::i18n::{fill, t};

/// 使用者看得到的磁碟；系統自己掛載的不列出。
pub fn drives() -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from("/")];
    let mounts = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    for path in user_mounts(&mounts) {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    // 在「檔案」裡連線的網路磁碟
    if let Some(folder) = network_folder() {
        let shares = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut shares: Vec<PathBuf> = shares.map(|s| s.path()).collect();
        shares.sort_unstable();
        paths.extend(shares);
    }
    paths
}

/// 所有的掛載點，不含系統產生的檔案系統。
pub fn mount_points() -> Vec<PathBuf> {
    const VIRTUAL: [&str; 6] = ["/proc", "/sys", "/dev", "/snap", "/run/user", "/run/lock"];
    let mounts = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let mut paths: Vec<PathBuf> = mounts
        .lines()
        .filter_map(|line| Some(unescape(line.split(' ').nth(1)?)))
        .filter(|path| !VIRTUAL.iter().any(|v| path.starts_with(v)))
        .collect();
    paths.sort_unstable();
    paths.dedup();
    paths
}

fn network_folder() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("gvfs"))
}

fn is_removable(path: &Path) -> bool {
    path.starts_with("/media") || path.starts_with("/run/media")
}

fn user_mounts(mounts: &str) -> Vec<PathBuf> {
    /// 系統用的位置，掛載在這裡的磁碟不必出現在側邊欄。
    const SYSTEM: [&str; 9] = [
        "/boot", "/efi", "/etc", "/home", "/run", "/snap", "/tmp", "/usr", "/var",
    ];
    mounts
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let (source, target) = (fields.next()?, unescape(fields.next()?));
            let disk = source.starts_with("/dev/") && !source.starts_with("/dev/loop");
            let shown = is_removable(&target)
                || target.starts_with("/mnt")
                || (disk && !SYSTEM.iter().any(|s| target.starts_with(s)));
            (shown && target != Path::new("/")).then_some(target)
        })
        .collect()
}

/// 路徑裡的空白等字元寫成 `\040` 這樣的八進位。
fn unescape(text: &str) -> PathBuf {
    let bytes = text.as_bytes();
    let mut path = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'\\')
            .then(|| std::str::from_utf8(bytes.get(i + 1..i + 4)?).ok())
            .flatten()
            .and_then(|code| u8::from_str_radix(code, 8).ok());
        path.push(code.unwrap_or(bytes[i]));
        i += if code.is_some() { 4 } else { 1 };
    }
    OsString::from_vec(path).into()
}

/// 家目錄、「下載」等資料夾，接著是「檔案」裡加的書籤。
pub fn quick_access() -> Vec<PathBuf> {
    let Some(user) = directories::UserDirs::new() else {
        return Vec::new();
    };
    let home = user.home_dir();
    let standard = [
        user.desktop_dir(),
        user.document_dir(),
        user.download_dir(),
        user.audio_dir(),
        user.picture_dir(),
        user.video_dir(),
    ];
    // 停用的資料夾會被設成家目錄
    let mut paths = vec![home.to_path_buf()];
    let standard = standard.into_iter().flatten().map(Path::to_path_buf);
    let bookmarks = directories::BaseDirs::new()
        .and_then(|dirs| fs::read_to_string(dirs.config_dir().join("gtk-3.0/bookmarks")).ok())
        .unwrap_or_default();
    for path in standard.chain(bookmark_paths(&bookmarks)) {
        if !paths.contains(&path) && path.is_dir() {
            paths.push(path);
        }
    }
    paths
}

/// 每行是「網址 名稱」，名稱可以省略。
fn bookmark_paths(text: &str) -> impl Iterator<Item = PathBuf> {
    text.lines()
        .filter_map(|line| uri_path(line.split(' ').next()?))
}

/// 側邊欄顯示的名稱。
pub fn name(path: &Path) -> Option<String> {
    if path == Path::new("/") {
        return Some(t("檔案系統").to_owned());
    }
    let name = path.file_name()?.to_string_lossy();
    if network_folder().is_some_and(|f| path.parent() == Some(&f)) {
        return Some(share_name(&name).unwrap_or_else(|| name.into_owned()));
    }
    Some(name.into_owned())
}

/// 網路磁碟的資料夾名稱是 `smb-share:server=主機,share=名稱` 這種格式。
fn share_name(name: &str) -> Option<String> {
    let (_, fields) = name.split_once(':')?;
    let field = |key: &str| {
        fields
            .split(',')
            .find_map(|f| f.strip_prefix(key)?.strip_prefix('='))
    };
    let server = field("server").or_else(|| field("host"))?.to_owned();
    Some(match field("share") {
        Some(share) => fill(
            "{server} 的 {share}",
            &[("server", server), ("share", share.to_owned())],
        ),
        None => server,
    })
}

/// 有專用圖示的位置。
pub fn icon(path: &Path) -> Option<&'static str> {
    if path == Path::new("/") {
        return Some("drive-harddisk");
    }
    if network_folder().is_some_and(|f| path.parent() == Some(&f)) {
        return Some("folder-remote");
    }
    // `/media/使用者/磁碟名稱`；再往下就是一般資料夾
    if is_removable(path) && path.components().count() <= 5 {
        return Some("drive-removable-media");
    }
    let user = directories::UserDirs::new()?;
    let known = [
        (Some(user.home_dir()), "user-home"),
        (user.desktop_dir(), "user-desktop"),
        (user.document_dir(), "folder-documents"),
        (user.download_dir(), "folder-download"),
        (user.audio_dir(), "folder-music"),
        (user.picture_dir(), "folder-pictures"),
        (user.video_dir(), "folder-videos"),
    ];
    known
        .into_iter()
        .find(|(known, _)| *known == Some(path))
        .map(|(_, icon)| icon)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_only_disks_people_use() {
        let mounts = "/dev/nvme0n1p1 / ext4 rw 0 0\n\
                      proc /proc proc rw 0 0\n\
                      /dev/nvme0n1p6 /boot/efi vfat rw 0 0\n\
                      /dev/loop3 /snap/x/1 squashfs ro 0 0\n\
                      /dev/sda1 /media/me/MY\\040USB vfat rw 0 0\n\
                      /dev/sdb1 /data ext4 rw 0 0\n\
                      nas:/share /mnt/nas nfs4 rw 0 0\n\
                      tmpfs /run/user/1000 tmpfs rw 0 0\n";
        let expected = ["/media/me/MY USB", "/data", "/mnt/nas"].map(PathBuf::from);
        assert_eq!(user_mounts(mounts), expected);
        assert!(drives().contains(&PathBuf::from("/")));
    }

    #[test]
    fn reads_bookmarks() {
        let text = "file:///home/me/%E6%96%87%E4%BB%B6 我的文件\nsftp://host/x\nfile:///b\n";
        let expected = ["/home/me/文件", "/b"].map(PathBuf::from);
        assert!(bookmark_paths(text).eq(expected));
        assert!(quick_access().iter().all(|p| p.is_absolute()));
    }

    #[test]
    fn network_shares_have_short_names() {
        let name = share_name("smb-share:server=nas,share=public").unwrap();
        assert!(name.contains("nas") && name.contains("public"));
        assert_eq!(share_name("sftp:host=pi,user=me").unwrap(), "pi");
        assert_eq!(share_name("其他"), None);
    }
}
