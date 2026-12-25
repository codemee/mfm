//! 壓縮成 zip。先寫到同一個資料夾的暫存檔，完成後改成不撞名的名稱。

use std::ffi::OsString;
use std::io::{Error, Read, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::copy::rename_exclusive;
use super::transfer::{Progress, temporary, unique};
use crate::i18n::t;

fn command(paths: &[PathBuf], folder: &Path, output: &Path) -> Command {
    if let [path] = paths {
        // 和 Finder 相同的做法，保留延伸屬性
        let mut command = Command::new("/usr/bin/ditto");
        command
            .args(["-c", "-k", "--sequesterRsrc", "--keepParent"])
            .arg(path)
            .arg(output);
        return command;
    }
    let mut command = Command::new("/usr/bin/tar");
    command
        .args(["--format", "zip", "-cf"])
        .arg(output)
        .arg("-C")
        .arg(folder)
        .arg("--");
    for name in paths.iter().filter_map(|p| p.file_name()) {
        // 加上 `./`，`@` 或 `-` 開頭的檔名才不會被當成參數
        let mut item = OsString::from("./");
        item.push(name);
        command.arg(item);
    }
    command
}

/// 壓縮同一個資料夾裡的項目，回傳產生的檔案；取消時回傳 `None`。
pub fn compress(paths: &[PathBuf], progress: &Progress) -> Result<Option<PathBuf>> {
    let folder = paths
        .first()
        .and_then(|p| p.parent())
        .ok_or_else(|| Error::other(t("無法處理這個項目")))?;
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
    let mut child = command(paths, folder, &temp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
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
            let done = Command::new("/usr/bin/ditto")
                .args(["-x", "-k"])
                .arg(archive)
                .arg(&out)
                .status();
            assert!(done.unwrap().success());
            assert_eq!(
                std::fs::read_to_string(out.join("夾/內.txt")).unwrap(),
                "內容"
            );
        }
        assert!(out.join("@x.txt").exists() && out.join("-y.txt").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
