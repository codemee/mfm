//! 壓縮成 zip 的指令。

use std::ffi::OsString;
use std::io::Result;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// 輸出檔已經確定不存在。
pub fn command(paths: &[PathBuf], folder: &Path, output: &Path) -> Result<Command> {
    if let [path] = paths {
        // 和 Finder 相同的做法，保留延伸屬性
        let mut command = Command::new("/usr/bin/ditto");
        command
            .stdout(Stdio::null())
            .args(["-c", "-k", "--sequesterRsrc", "--keepParent"])
            .arg(path)
            .arg(output);
        return Ok(command);
    }
    let mut command = Command::new("/usr/bin/tar");
    command
        .stdout(Stdio::null())
        .args(["--format", "zip", "-cf"])
        .arg(output)
        .arg("-C")
        .arg(folder)
        .arg("--");
    for name in paths.iter().filter_map(|p| p.strip_prefix(folder).ok()) {
        // 加上 `./`，`@` 或 `-` 開頭的檔名才不會被當成參數
        let mut item = OsString::from("./");
        item.push(name);
        command.arg(item);
    }
    Ok(command)
}
