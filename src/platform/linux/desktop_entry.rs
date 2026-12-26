//! 應用程式選單的項目與圖示，做法沿用 FEditor。
//!
//! Linux 的執行檔不能內嵌圖示，選單與 Dock 的圖示要靠 `.desktop` 檔與圖示資料夾提供。
//! 是否已加入以檔案為準，不另外記在設定裡；只更新或移除 mfm 建立的檔案。

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::launch::{associations, candidates};
use crate::i18n::fill;

/// 內容範本，`Exec` 換成執行檔的實際位置。
const TEMPLATE: &str = include_str!("../../../assets/mfm.desktop");

/// 寫在檔案裡的標記，用來認出是 mfm 建立的。
const MARKER: &str = "X-Mfm-Managed=true";

/// 256 像素，要放在同尺寸的圖示資料夾，否則會縮放而變糊。
const ICON: &[u8] = include_bytes!("../../../assets/icon.png");

fn entry_path(data: &Path) -> PathBuf {
    data.join("applications/mfm.desktop")
}

fn icon_path(data: &Path) -> PathBuf {
    data.join("icons/hicolor/256x256/apps/mfm.png")
}

/// `Exec` 的執行檔參數：雙引號包起來，特殊字元依規格跳脫（反斜線在檔案裡還要再加倍）。
fn quote(path: &str) -> String {
    let mut text = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' => text.extend(["\\\\", c.encode_utf8(&mut [0; 4])]),
            '\\' => text.push_str(r"\\\\"),
            '%' => text.push_str("%%"),
            c => text.push(c),
        }
    }
    text.push('"');
    text
}

/// 去掉執行檔位置，以及 0.2.3 以後才加進範本的內容。
fn without_exec(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .filter(|line| !line.starts_with("Exec=") && !line.starts_with("StartupNotify="))
}

/// `exe` 無法寫進選單項目時回傳 `None`。
fn entry_text(exe: &Path) -> Option<String> {
    let exe = exe.to_str().filter(|exe| !exe.contains(['\n', '\r']))?;
    let mut text = String::new();
    for line in TEMPLATE.lines() {
        if line.starts_with("Exec=") {
            text.push_str(&format!("Exec={} %f\n", quote(exe)));
        } else {
            text.push_str(&format!("{line}\n"));
        }
    }
    Some(text + MARKER + "\n")
}

/// 是不是 mfm 建立的；依 0.2.1 以前的說明手動安裝的也算。
fn is_ours(entry: &Path) -> bool {
    fs::read_to_string(entry).is_ok_and(|text| {
        text.lines().any(|line| line == MARKER) || without_exec(&text).eq(without_exec(TEMPLATE))
    })
}

fn failed(path: &Path, error: impl ToString) -> String {
    fill(
        "無法更新應用程式選單：{path}：{error}",
        &[
            ("path", path.display().to_string()),
            ("error", error.to_string()),
        ],
    )
}

/// 內容不同才寫入；回傳有沒有寫。
fn write(path: &Path, bytes: &[u8]) -> Result<bool, String> {
    if fs::read(path).is_ok_and(|old| old == bytes) {
        return Ok(false);
    }
    let folder = path.parent().unwrap_or(path);
    fs::create_dir_all(folder).map_err(|e| failed(folder, e))?;
    fs::write(path, bytes).map_err(|e| failed(path, e))?;
    Ok(true)
}

/// 回傳有沒有改變。
fn install(data: &Path, exe: &Path) -> Result<bool, String> {
    let entry = entry_path(data);
    if entry.symlink_metadata().is_ok() && !is_ours(&entry) {
        return Err(fill(
            "{path} 不是 mfm 建立的，沒有更動",
            &[("path", entry.display().to_string())],
        ));
    }
    let text = entry_text(exe).ok_or_else(|| {
        fill(
            "執行檔的路徑不能用在應用程式選單：{path}",
            &[("path", exe.display().to_string())],
        )
    })?;
    // 先放圖示，選單讀到新項目時才找得到
    let icon = write(&icon_path(data), ICON)?;
    Ok(write(&entry, text.as_bytes())? || icon)
}

fn remove(data: &Path) -> Result<bool, String> {
    let entry = entry_path(data);
    if !is_ours(&entry) {
        return Ok(false);
    }
    for path in [entry, icon_path(data)] {
        match fs::remove_file(&path) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(failed(&path, e)),
            _ => {}
        }
    }
    Ok(true)
}

/// 目前執行檔的位置。執行中被新版取代時，系統會在路徑後面加上 ` (deleted)`。
fn current_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let replaced = exe.to_str().and_then(|e| e.strip_suffix(" (deleted)"));
    Some(match replaced {
        Some(path) if !exe.exists() => path.into(),
        _ => exe,
    })
}

/// 請桌面環境更新；沒有這些程式也沒關係。
fn refresh(data: &Path, exe: &Path, on: bool) {
    // 圖示資料夾的時間比快取新，桌面才不會沿用舊的快取
    if let Ok(folder) = fs::File::open(data.join("icons/hicolor")) {
        let _ = folder.set_modified(std::time::SystemTime::now());
    }
    let mut database = Command::new("update-desktop-database");
    database.arg(data.join("applications"));
    // 檔案管理員裡執行檔的圖示
    let mut icon = Command::new("gio");
    icon.arg("set");
    if on {
        icon.arg(exe).arg("metadata::custom-icon");
        icon.arg(super::xdg::file_uri(&icon_path(data)));
    } else {
        icon.args(["-t", "unset"]).arg(exe);
        icon.arg("metadata::custom-icon");
    }
    std::thread::spawn(move || {
        for mut command in [database, icon] {
            let _ = command
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    });
}

fn data_dir() -> Option<PathBuf> {
    Some(directories::BaseDirs::new()?.data_dir().to_path_buf())
}

/// 是否已加入應用程式選單；`None` 表示這個系統不需要。
pub fn in_app_menu() -> Option<bool> {
    Some(is_ours(&entry_path(&data_dir()?)))
}

/// 加入應用程式選單（已加入時更新成目前執行檔的位置）或移除。
pub fn set_app_menu(on: bool) -> Result<(), String> {
    let (Some(data), Some(exe)) = (data_dir(), current_exe()) else {
        return Ok(());
    };
    let changed = if on {
        install(&data, &exe)?
    } else {
        // 選單項目不見之後，系統就找不到 mfm 了
        set_opens_folders(false)?;
        remove(&data)?
    };
    if changed {
        refresh(&data, &exe, on);
    }
    Ok(())
}

const FOLDER: &str = "inode/directory";
const ENTRY: &str = "mfm.desktop";
const DEFAULTS: &str = "[Default Applications]";

/// 在 `mimeapps.list` 的內容裡，把 mfm 放到開啟資料夾的第一順位，或拿掉它。
///
/// 原本指定的程式留在後面，拿掉 mfm 就回到原狀；其他內容一字不改。
fn with_folder_handler(text: &str, on: bool) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let section = lines.iter().position(|line| line.trim() == DEFAULTS);
    let found = section.and_then(|start| {
        let rest = lines.iter().enumerate().skip(start + 1);
        rest.take_while(|(_, line)| !line.trim_start().starts_with('['))
            .find(|(_, line)| {
                line.split_once('=')
                    .is_some_and(|(key, _)| key.trim() == FOLDER)
            })
            .map(|(at, _)| at)
    });
    let old = found.and_then(|at| lines[at].split_once('=').map(|(_, apps)| apps.to_owned()));
    let others: Vec<&str> = old
        .iter()
        .flat_map(|apps| apps.split(';'))
        .map(str::trim)
        .filter(|app| !app.is_empty() && *app != ENTRY)
        .collect();
    let apps: Vec<&str> = on.then_some(ENTRY).into_iter().chain(others).collect();
    let line = format!("{FOLDER}={};", apps.join(";"));
    match (found, section) {
        (Some(at), _) if apps.is_empty() => {
            lines.remove(at);
        }
        (Some(at), _) => lines[at] = line,
        (None, _) if !on => {}
        (None, Some(at)) => lines.insert(at + 1, line),
        (None, None) => {
            if lines.last().is_some_and(|last| !last.is_empty()) {
                lines.push(String::new());
            }
            lines.extend([DEFAULTS.to_owned(), line]);
        }
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// 系統是否用 mfm 開啟資料夾；`None` 表示這個系統不支援。
pub fn opens_folders() -> Option<bool> {
    let (defaults, _) = candidates(&associations(), &[FOLDER.to_owned()]);
    Some(defaults.first().is_some_and(|app| app == ENTRY) && in_app_menu() == Some(true))
}

/// 改用 mfm 開啟資料夾，或還原。系統靠選單項目找到 mfm，所以會一併加入應用程式選單。
pub fn set_opens_folders(on: bool) -> Result<(), String> {
    if on {
        set_app_menu(true)?;
    }
    let Some(dirs) = directories::BaseDirs::new() else {
        return Ok(());
    };
    let file = dirs.config_dir().join("mimeapps.list");
    // 可能是指向別處的連結，要改的是它指到的檔案
    let file = file.canonicalize().unwrap_or(file);
    let old = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(cannot_change(e)),
    };
    let new = with_folder_handler(&old, on);
    if new.lines().eq(old.lines()) {
        return Ok(());
    }
    // 這個檔案也記著其他類型的預設程式，寫到一半中斷不能毀掉它
    let temp = file.with_extension("list.mfm");
    fs::create_dir_all(dirs.config_dir())
        .and_then(|()| fs::write(&temp, new))
        .and_then(|()| fs::rename(&temp, &file))
        .map_err(cannot_change)
}

fn cannot_change(error: std::io::Error) -> String {
    fill(
        "無法變更開啟資料夾的程式：{error}",
        &[("error", error.to_string())],
    )
}

/// 執行檔的位置記在選單項目裡，由 [`set_app_menu`] 更新。
pub fn update_folder_handler() -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mfm-entry-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("applications")).unwrap();
        dir
    }

    #[test]
    fn quotes_the_executable() {
        let text = entry_text(Path::new("/opt/my tools/mfm")).unwrap();
        assert!(text.contains("\nExec=\"/opt/my tools/mfm\" %f\n"), "{text}");
        assert!(text.contains("\nIcon=mfm\n") && text.contains("\nStartupWMClass=mfm\n"));
        assert_eq!(quote("/a$b\"c"), r#""/a\\$b\\"c""#);
        assert_eq!(quote(r"/a\b"), r#""/a\\\\b""#);
        assert_eq!(quote("/100%"), "\"/100%%\"");
        assert!(entry_text(Path::new("/a\nb")).is_none());
    }

    #[test]
    fn installs_follows_the_executable_and_removes() {
        let data = temp("install");
        let entry = entry_path(&data);
        assert_eq!(install(&data, Path::new("/old/mfm")), Ok(true));
        assert_eq!(fs::read(icon_path(&data)).unwrap(), ICON);
        assert_eq!(install(&data, Path::new("/old/mfm")), Ok(false));
        assert_eq!(install(&data, Path::new("/new/mfm")), Ok(true));
        let text = fs::read_to_string(&entry).unwrap();
        assert!(text.contains("/new/mfm") && !text.contains("/old/mfm"));
        assert_eq!(remove(&data), Ok(true));
        assert!(!entry.exists() && !icon_path(&data).exists());
        assert_eq!(remove(&data), Ok(false));
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn takes_over_only_its_own_files() {
        let data = temp("ours");
        let entry = entry_path(&data);
        // 依舊版說明手動安裝的
        let manual = TEMPLATE.replace("Exec=mfm", "Exec=/home/a/.local/bin/mfm");
        fs::write(&entry, manual).unwrap();
        assert!(is_ours(&entry));
        assert_eq!(install(&data, Path::new("/x/mfm")), Ok(true));
        // 使用者自己寫的
        let own = "[Desktop Entry]\nName=mfm\nExec=mfm\n";
        fs::write(&entry, own).unwrap();
        assert!(install(&data, Path::new("/x/mfm")).is_err());
        assert_eq!(remove(&data), Ok(false));
        assert_eq!(fs::read_to_string(&entry).unwrap(), own);
        fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn takes_folders_over_and_gives_them_back() {
        let original = "# 註解\n[Added Associations]\ninode/directory=x.desktop;\n\n\
                        [Default Applications]\ntext/plain=a.desktop\n\
                        inode/directory=nautilus.desktop\n\n[Other]\na=b\n";
        let on = with_folder_handler(original, true);
        assert!(
            on.contains("\ninode/directory=mfm.desktop;nautilus.desktop;\n"),
            "{on}"
        );
        assert_eq!(with_folder_handler(&on, true), on);
        let off = with_folder_handler(&on, false);
        let expected = original.replace("=nautilus.desktop\n", "=nautilus.desktop;\n");
        assert_eq!(off, expected);
        // 原本沒有指定
        for text in ["", "[Default Applications]\ntext/plain=a.desktop\n"] {
            let on = with_folder_handler(text, true);
            assert!(on.contains("[Default Applications]\ninode/directory=mfm.desktop;\n"));
            assert!(!with_folder_handler(&on, false).contains("inode/directory"));
        }
        assert_eq!(with_folder_handler("", false), "");
    }

    #[test]
    fn icon_folder_matches_its_size() {
        let side = |at: usize| u32::from_be_bytes(ICON[at..at + 4].try_into().unwrap());
        assert_eq!((side(16), side(20)), (256, 256));
    }
}
