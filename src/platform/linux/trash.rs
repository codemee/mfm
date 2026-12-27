//! 移到垃圾桶與列出內容，依照 freedesktop.org 的 Trash 規格，和 GNOME、KDE 等檔案管理員共用。
//!
//! 和家目錄同一個磁碟的項目放在 `~/.local/share/Trash`，其他磁碟放在各自最上層的
//! `.Trash/使用者編號` 或 `.Trash-使用者編號`，不會跨磁碟搬動內容。

use std::ffi::OsString;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Error, ErrorKind, Result, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant, SystemTime};

use super::copy::rename_exclusive;
use super::places::mount_points;
use super::xdg::{encode, uri_path};
use crate::platform::trash::Trashed;

/// 沒有回應的網路磁碟最多等多久。
const VOLUME_TIMEOUT: Duration = Duration::from_secs(2);

fn home_trash() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|dirs| dirs.data_dir().join("Trash"))
}

/// 移到垃圾桶，回傳在垃圾桶裡的位置；磁碟沒有垃圾桶時錯誤種類為 `Unsupported`。
pub fn trash(path: &Path) -> Result<PathBuf> {
    trash_with(path, home_trash().as_deref())
}

fn trash_with(path: &Path, home: Option<&Path>) -> Result<PathBuf> {
    // 只解析上層資料夾：要丟的是符號連結本身，不是它指向的檔案
    let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
    let parent = path
        .parent()
        .ok_or(ErrorKind::InvalidInput)?
        .canonicalize()?;
    let path = parent.join(name);
    path.symlink_metadata()?;
    let device = parent.metadata()?.dev();

    if let Some(home) = home
        && prepare(home).is_ok()
        && home.metadata()?.dev() == device
    {
        return put(&path, &path, home);
    }
    // 磁碟的最上層：再往上就是別的磁碟
    let top = parent
        .ancestors()
        .take_while(|p| p.metadata().is_ok_and(|m| m.dev() == device))
        .last()
        .unwrap_or(&parent);
    let bin = volume_trash(top).ok_or(ErrorKind::Unsupported)?;
    let relative = path.strip_prefix(top).unwrap_or(&path);
    put(&path, relative, &bin)
}

/// 現有的垃圾桶，以及其他磁碟的垃圾桶所在的最上層資料夾。
fn bins() -> Vec<(PathBuf, Option<PathBuf>)> {
    let mut bins: Vec<_> = home_trash().map(|bin| (bin, None)).into_iter().collect();
    // 每個磁碟各用一條執行緒查，沒有回應的不會拖住其他磁碟
    let (tx, rx) = channel();
    for top in mount_points() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send((existing_trash(&top), top));
        });
    }
    drop(tx);
    let deadline = Instant::now() + VOLUME_TIMEOUT;
    let mut others = Vec::new();
    while let Ok((found, top)) = rx.recv_timeout(deadline - Instant::now().min(deadline)) {
        others.extend(found.into_iter().map(|bin| (bin, Some(top.clone()))));
    }
    // 回答的先後不一定，排序後清單才穩定
    others.sort_unstable();
    bins.extend(others);
    bins
}

/// 磁碟上已經有的、自己的垃圾桶。
fn existing_trash(top: &Path) -> Vec<PathBuf> {
    // SAFETY: 沒有參數，一定成功
    let user = unsafe { libc::getuid() };
    let shared = top.join(".Trash").join(user.to_string());
    [shared, top.join(format!(".Trash-{user}"))]
        .into_iter()
        .filter(|bin| {
            bin.symlink_metadata()
                .is_ok_and(|m| m.is_dir() && m.uid() == user)
        })
        .collect()
}

/// 內容有變動時要重讀的資料夾。
pub fn trash_folders() -> Vec<PathBuf> {
    bins().iter().map(|(bin, _)| bin.join("files")).collect()
}

/// 所有磁碟的垃圾桶裡的項目。
pub fn trash_items() -> std::result::Result<Vec<Trashed>, String> {
    let mut items = Vec::new();
    for (bin, top) in bins() {
        match list(&bin, top.as_deref()) {
            Ok(found) => items.extend(found),
            // 其他磁碟讀不到時，仍然列出其餘的項目
            Err(error) if top.is_none() => return Err(error.to_string()),
            Err(_) => {}
        }
    }
    Ok(items)
}

pub fn trash_has_items() -> bool {
    trash_folders()
        .iter()
        .any(|folder| fs::read_dir(folder).is_ok_and(|mut items| items.next().is_some()))
}

fn list(bin: &Path, top: Option<&Path>) -> Result<Vec<Trashed>> {
    let items = match fs::read_dir(bin.join("files")) {
        Ok(items) => items,
        // 從來沒有丟過東西
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut found = Vec::new();
    for item in items {
        let file = item?.file_name();
        let mut info = file.clone();
        info.push(".trashinfo");
        let info = fs::read(bin.join("info").join(info)).unwrap_or_default();
        let (from, deleted) = parse_info(&String::from_utf8_lossy(&info), top);
        let name = from.as_deref().and_then(Path::file_name).unwrap_or(&file);
        found.push(Trashed {
            name: name.to_string_lossy().into_owned(),
            bin: bin.join("files").join(&file),
            from,
            deleted,
        });
    }
    Ok(found)
}

/// 讀出原本的位置與刪除時間。`top` 是其他磁碟的最上層，那裡的路徑以它為準。
fn parse_info(text: &str, top: Option<&Path>) -> (Option<PathBuf>, Option<SystemTime>) {
    let value = |key: &str| {
        let mut lines = text.lines();
        lines.find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
    };
    let from = value("Path").and_then(|path| {
        let path = uri_path(&format!("file:///{path}"))?;
        let path: PathBuf = path.components().collect();
        let path = match top {
            Some(top) if !path.starts_with(top) => top.join(path.strip_prefix("/").ok()?),
            _ => path,
        };
        // 隨身碟上的紀錄可能是別人寫的，不能指到磁碟外面
        let inside = !path.components().any(|c| c == Component::ParentDir);
        (inside && path.file_name().is_some()).then_some(path)
    });
    let deleted = value("DeletionDate").and_then(|date| {
        let date = chrono::NaiveDateTime::parse_from_str(date.trim(), "%Y-%m-%dT%H:%M:%S").ok()?;
        let date = date.and_local_timezone(chrono::Local).earliest()?;
        Some(date.into())
    });
    (from, deleted)
}

/// 建立垃圾桶裡的兩個資料夾，只有自己能讀。
fn prepare(bin: &Path) -> Result<()> {
    for name in ["files", "info"] {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(bin.join(name))?;
    }
    Ok(())
}

/// 其他磁碟上自己的垃圾桶；不能建立時回傳 `None`。
fn volume_trash(top: &Path) -> Option<PathBuf> {
    // SAFETY: 沒有參數，一定成功
    let user = unsafe { libc::getuid() };
    let shared = top.join(".Trash");
    // 規格要求：共用的垃圾桶必須是設了 sticky bit 的真實資料夾，否則不能用
    if shared
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() && m.mode() & 0o1000 != 0)
        && let Some(bin) = own_trash(shared.join(user.to_string()), user)
    {
        return Some(bin);
    }
    own_trash(top.join(format!(".Trash-{user}")), user)
}

/// 必須是屬於自己的真實資料夾，避免把檔案交給別人準備的位置。
fn own_trash(bin: PathBuf, user: u32) -> Option<PathBuf> {
    match DirBuilder::new().mode(0o700).create(&bin) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    let meta = bin.symlink_metadata().ok()?;
    (meta.is_dir() && meta.uid() == user && prepare(&bin).is_ok()).then_some(bin)
}

/// 先建立 `.trashinfo` 佔住名稱，再把項目移進去；失敗時不留下紀錄。
fn put(path: &Path, recorded: &Path, bin: &Path) -> Result<PathBuf> {
    let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
    let info = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        encode(recorded),
        chrono::Local::now().format("%Y-%m-%dT%H:%M:%S")
    );
    let mut base = name.to_os_string();
    let mut number = 1;
    loop {
        let name = numbered(&base, number);
        number += 1;
        let mut info_name = name.clone();
        info_name.push(".trashinfo");
        let info_path = bin.join("info").join(info_name);
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&info_path)
        {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            // 加上副檔名後太長：垃圾桶裡改用短名稱，原本的名稱記在紀錄裡
            Err(e) if e.kind() == ErrorKind::InvalidFilename && base != "mfm" => {
                base = "mfm".into();
                number = 1;
                continue;
            }
            Err(e) => return Err(e),
        };
        let target = bin.join("files").join(name);
        let result = file
            .write_all(info.as_bytes())
            .and_then(|()| rename_exclusive(path, &target));
        let Err(error) = result else {
            return Ok(target);
        };
        let _ = fs::remove_file(&info_path);
        match error.kind() {
            // 只有內容、沒有紀錄的殘留項目，換下一個名稱
            ErrorKind::AlreadyExists => {}
            // 同一個磁碟的另一個掛載點
            ErrorKind::CrossesDevices => return Err(Error::new(ErrorKind::Unsupported, error)),
            _ => return Err(error),
        }
    }
}

/// 項目從垃圾桶放回去之後，刪掉它的 `.trashinfo` 紀錄。
pub fn untrashed(bin: &Path) {
    let (Some(name), Some(root)) = (bin.file_name(), bin.ancestors().nth(2)) else {
        return;
    };
    let mut name = name.to_os_string();
    name.push(".trashinfo");
    let _ = fs::remove_file(root.join("info").join(name));
}

/// `a.txt`、`a.2.txt`、`a.3.txt`…
fn numbered(name: &OsString, number: u32) -> OsString {
    if number == 1 {
        return name.clone();
    }
    let path = Path::new(name);
    let mut result = path.file_stem().unwrap_or_default().to_os_string();
    result.push(format!(".{number}"));
    if let Some(extension) = path.extension() {
        result.push(".");
        result.push(extension);
    }
    result
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    /// 測試用的資料夾，垃圾桶也在裡面，不會碰到真正的垃圾桶。
    fn sandbox(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mfm-trash-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("work")).unwrap();
        dir.canonicalize().unwrap()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn records_where_the_item_came_from() {
        let dir = sandbox("record");
        let bin = dir.join("Trash");
        let file = dir.join("work/中 文%.txt");
        fs::write(&file, "內容").unwrap();
        trash_with(&file, Some(&bin)).unwrap();
        assert!(!file.exists());
        assert_eq!(
            fs::read_to_string(bin.join("files/中 文%.txt")).unwrap(),
            "內容"
        );
        let info = fs::read_to_string(bin.join("info/中 文%.txt.trashinfo")).unwrap();
        let lines: Vec<&str> = info.lines().collect();
        assert_eq!(lines[0], "[Trash Info]");
        assert_eq!(
            lines[1],
            format!(
                "Path={}/work/%E4%B8%AD%20%E6%96%87%25.txt",
                dir.to_str().unwrap()
            )
        );
        assert!(lines[2].starts_with("DeletionDate=20") && lines[2].len() == 32);
        assert_eq!(bin.metadata().unwrap().mode() & 0o777, 0o700);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lists_names_and_origins() {
        let dir = sandbox("list");
        let bin = dir.join("Trash");
        assert!(list(&bin, None).unwrap().is_empty());
        let file = dir.join("work/中 文%.txt");
        for text in ["1", "2"] {
            fs::write(&file, text).unwrap();
            trash_with(&file, Some(&bin)).unwrap();
        }
        // 沒有紀錄的項目也要列出，才清得掉
        fs::write(bin.join("files/orphan"), "").unwrap();
        let mut items = list(&bin, None).unwrap();
        items.sort_by(|a, b| a.bin.cmp(&b.bin));
        let known: Vec<_> = items.iter().filter(|i| i.from.is_some()).collect();
        assert_eq!((items.len(), known.len()), (3, 2));
        for item in known {
            assert_eq!(item.name, "中 文%.txt");
            assert_eq!(item.from.as_ref(), Some(&file));
            let age = item.deleted.unwrap().elapsed().unwrap_or_default();
            assert!(age < Duration::from_secs(60));
        }
        assert!(items.iter().any(|i| i.name == "orphan"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn origins_stay_on_their_own_volume() {
        let origin = |path: &str, top: Option<&str>| {
            parse_info(
                &format!("[Trash Info]\nPath={path}\nDeletionDate=x\n"),
                top.map(Path::new),
            )
            .0
        };
        let usb = Some("/media/usb");
        let expected = Some(PathBuf::from("/media/usb/a b/c.txt"));
        assert_eq!(origin("a%20b/c.txt", usb), expected);
        assert_eq!(origin("/media/usb/a%20b/c.txt", usb), expected);
        assert_eq!(
            origin("/home/me/.bashrc", usb),
            Some("/media/usb/home/me/.bashrc".into())
        );
        assert_eq!(origin("../../home/me/x", usb), None);
        assert_eq!(origin("/home/me/x", None), Some("/home/me/x".into()));
        assert_eq!(origin("", None), None);
    }

    #[test]
    fn same_names_are_all_kept() {
        let dir = sandbox("names");
        let bin = dir.join("Trash");
        let file = dir.join("work/a.txt");
        for text in ["1", "2", "3"] {
            fs::write(&file, text).unwrap();
            trash_with(&file, Some(&bin)).unwrap();
        }
        assert_eq!(names(&bin.join("files")), ["a.2.txt", "a.3.txt", "a.txt"]);
        assert_eq!(names(&bin.join("info")).len(), 3);
        for (name, text) in [("a.txt", "1"), ("a.2.txt", "2"), ("a.3.txt", "3")] {
            assert_eq!(
                fs::read_to_string(bin.join("files").join(name)).unwrap(),
                text
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn trashes_the_link_not_its_target() {
        let dir = sandbox("link");
        let bin = dir.join("Trash");
        fs::write(dir.join("work/keep.txt"), "k").unwrap();
        let link = dir.join("work/link");
        symlink(dir.join("work/keep.txt"), &link).unwrap();
        trash_with(&link, Some(&bin)).unwrap();
        assert_eq!(names(&dir.join("work")), ["keep.txt"]);
        assert!(
            bin.join("files/link")
                .symlink_metadata()
                .unwrap()
                .is_symlink()
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn accepts_the_longest_names() {
        let dir = sandbox("long");
        let bin = dir.join("Trash");
        let file = dir.join("work").join("長".repeat(85));
        fs::write(&file, "a").unwrap();
        trash_with(&file, Some(&bin)).unwrap();
        assert_eq!(names(&bin.join("files")), ["mfm"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failure_leaves_no_record() {
        let dir = sandbox("failure");
        let bin = dir.join("Trash");
        assert!(trash_with(&dir.join("work/missing"), Some(&bin)).is_err());
        // 垃圾桶不能放進自己裡面
        let folder = dir.join("work");
        let inside = folder.join("Trash");
        assert!(trash_with(&folder, Some(&inside)).is_err());
        assert!(folder.exists());
        assert!(names(&inside.join("info")).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn volume_trash_must_be_our_own_folder() {
        let dir = sandbox("volume");
        let top = dir.join("work");
        // SAFETY: 沒有參數，一定成功
        let user = unsafe { libc::getuid() };
        let own = top.join(format!(".Trash-{user}"));
        // 別人先放好的符號連結不能用
        symlink(&dir, &own).unwrap();
        assert_eq!(volume_trash(&top), None);
        fs::remove_file(&own).unwrap();
        assert_eq!(volume_trash(&top), Some(own));
        // 沒有 sticky bit 的共用垃圾桶不能用，有的話優先
        let shared = top.join(".Trash");
        fs::create_dir(&shared).unwrap();
        assert!(volume_trash(&top).unwrap().starts_with(&top));
        assert!(!volume_trash(&top).unwrap().starts_with(&shared));
        let sticky = std::os::unix::fs::PermissionsExt::from_mode(0o1777);
        fs::set_permissions(&shared, sticky).unwrap();
        assert_eq!(volume_trash(&top), Some(shared.join(user.to_string())));
        fs::remove_dir_all(dir).unwrap();
    }

    /// `/dev/shm` 通常是另一個檔案系統，用來確認不會跨磁碟搬動。
    #[test]
    fn other_volumes_use_their_own_trash() {
        let dir = sandbox("other");
        let bin = dir.join("Trash");
        let shm = Path::new("/dev/shm").join(format!("mfm-trash-{}", std::process::id()));
        if fs::create_dir(&shm).is_err() {
            return;
        }
        let different = shm.metadata().unwrap().dev() != dir.metadata().unwrap().dev();
        if different {
            let file = shm.join("a.txt");
            fs::write(&file, "a").unwrap();
            let own = own_trash(shm.join("bin"), unsafe { libc::getuid() }).unwrap();
            // 家目錄的垃圾桶在別的磁碟：改名會失敗，而且檔案還在原處
            prepare(&bin).unwrap();
            let error = put(&file, &file, &bin).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::Unsupported);
            assert!(file.exists() && names(&bin.join("info")).is_empty());
            put(&file, Path::new("a.txt"), &own).unwrap();
            let info = fs::read_to_string(own.join("info/a.txt.trashinfo")).unwrap();
            assert!(info.contains("\nPath=a.txt\n"));
        }
        fs::remove_dir_all(shm).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}
