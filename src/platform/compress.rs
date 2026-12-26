//! 壓縮成 zip（macOS 與 Linux 共用）；實際壓縮的指令由各系統的 `archive_command` 提供。
//!
//! 先寫到同一個資料夾的暫存檔，完成後改成不撞名的名稱。

use std::ffi::OsString;
use std::io::{Error, Read, Result};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use super::native::archive_command;
use super::native::copy::rename_exclusive;
use super::transfer::{Progress, temporary, unique};
use crate::i18n::t;

/// 包含所有項目的最內層資料夾。
fn common_folder(paths: &[PathBuf]) -> Option<&Path> {
    let first = paths.first()?.parent()?;
    first.ancestors().find(|folder| {
        paths
            .iter()
            .all(|p| p.parent().is_some_and(|p| p.starts_with(folder)))
    })
}

/// 壓縮後回傳產生的檔案；取消時回傳 `None`。
///
/// 項目來自不同的資料夾時，放在共同的上層資料夾，並保留各自的相對位置，同名的檔案才不會混在一起。
pub fn compress(paths: &[PathBuf], progress: &Progress) -> Result<Option<PathBuf>> {
    let folder = common_folder(paths).ok_or_else(|| Error::other(t("無法處理這個項目")))?;
    let name = match paths {
        [path] => {
            progress.set_name(path);
            let mut name = path.file_name().unwrap_or_default().to_os_string();
            name.push(".zip");
            name
        }
        _ => OsString::from(t("封存.zip")),
    };
    let temp = temporary(folder);
    let mut child = archive_command(paths, folder, &temp)?
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let status = loop {
        if progress.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(&temp);
            return Ok(None);
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !status.success() {
        let _ = std::fs::remove_file(&temp);
        let mut text = String::new();
        if let Some(mut errors) = child.stderr.take() {
            let _ = errors.read_to_string(&mut text);
        }
        return Err(Error::other(text.trim().to_owned()));
    }
    loop {
        let mut target = folder.join(&name);
        if target.symlink_metadata().is_ok() {
            target = unique(&target, false, false);
        }
        match rename_exclusive(&temp, &target) {
            Ok(()) => return Ok(Some(target)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                let _ = std::fs::remove_file(&temp);
                return Err(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn makes_archives_without_overwriting() {
        let dir = std::env::temp_dir().join(format!("mfm-zip-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("夾")).unwrap();
        std::fs::write(dir.join("夾/內.txt"), "內容").unwrap();
        std::fs::write(dir.join("@x.txt"), "x").unwrap();
        std::fs::write(dir.join("-y.txt"), "y").unwrap();
        std::fs::write(dir.join("夾.zip"), "原有的").unwrap();
        let progress = Progress::default();
        let one = compress(&[dir.join("夾")], &progress).unwrap().unwrap();
        assert_eq!(one, dir.join("夾 2.zip"));
        assert_eq!(
            std::fs::read(dir.join("夾.zip")).unwrap(),
            "原有的".as_bytes()
        );
        let all = [dir.join("夾"), dir.join("@x.txt"), dir.join("-y.txt")];
        let many = compress(&all, &progress).unwrap().unwrap();
        // 解開來確認內容
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        for archive in [&one, &many] {
            let mut extract = if cfg!(target_os = "macos") {
                let mut command = Command::new("/usr/bin/ditto");
                command.args(["-x", "-k"]).arg(archive).arg(&out);
                command
            } else {
                let mut command = Command::new("unzip");
                command.args(["-q", "-o"]).arg(archive).arg("-d").arg(&out);
                command
            };
            assert!(extract.status().unwrap().success());
            assert_eq!(
                std::fs::read_to_string(out.join("夾/內.txt")).unwrap(),
                "內容"
            );
        }
        assert!(out.join("@x.txt").exists() && out.join("-y.txt").exists());
        // 搜尋結果來自不同的資料夾，同名的檔案各自保留
        std::fs::create_dir_all(dir.join("甲/乙")).unwrap();
        std::fs::write(dir.join("甲/同名.txt"), "1").unwrap();
        std::fs::write(dir.join("甲/乙/同名.txt"), "2").unwrap();
        let apart = [dir.join("甲/乙/同名.txt"), dir.join("甲/同名.txt")];
        let archive = compress(&apart, &progress).unwrap().unwrap();
        assert_eq!(archive.parent(), Some(dir.join("甲").as_path()));
        let mut list = Command::new(if cfg!(target_os = "macos") {
            "/usr/bin/tar"
        } else {
            "unzip"
        });
        let list = list
            .arg(if cfg!(target_os = "macos") {
                "-tf"
            } else {
                "-Z1"
            })
            .arg(&archive)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&list.stdout).lines().count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
