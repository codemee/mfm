//! 壓縮成 zip 的指令。

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::xdg::find_program;
use crate::i18n::t;

/// 輸出檔已經確定不存在。
pub fn command(paths: &[PathBuf], folder: &Path, output: &Path) -> Result<Command> {
    let Some(program) = find_program("zip") else {
        let message = t("找不到 zip 程式，請先用套件管理員安裝 zip。");
        return Err(Error::new(ErrorKind::NotFound, message));
    };
    let mut command = Command::new(program);
    // 由標準輸出寫檔：zip 自己寫檔時會另外產生暫存檔，取消後會留在資料夾裡
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?;
    command
        .stdout(file)
        .current_dir(folder)
        // 語系不是 UTF-8 時，zip 會讀不到中文檔名
        .env("LC_ALL", "C.UTF-8")
        // 符號連結存成連結；檔名用其他系統也認得的 UTF-8
        .args(["-r", "-q", "-y", "-UN=UTF8", "-", "--"]);
    for name in paths.iter().filter_map(|p| p.strip_prefix(folder).ok()) {
        // 加上 `./`，`@` 或 `-` 開頭的檔名才不會被當成參數
        let mut item = OsString::from("./");
        item.push(name);
        command.arg(item);
    }
    Ok(command)
}
