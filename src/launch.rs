//! 啟動參數：要開啟的資料夾，或要還原的視窗。

use std::ffi::OsString;
use std::path::PathBuf;

use crate::session::WINDOW_ARG;

/// 把已開啟的視窗帶到最前面，沒有才開新視窗（Windows 的 `Win+E`）。
pub const SHOW: &str = "--show";

#[derive(Debug, Default, PartialEq)]
pub struct Launch {
    pub folder: Option<PathBuf>,
    pub show: bool,
    /// 還原其他視窗時，mfm 指定給自己的編號；一定要開新視窗。
    pub window: Option<u32>,
}

impl Launch {
    /// `args` 不含程式本身。
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Self {
        let mut launch = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            if arg == WINDOW_ARG {
                launch.window = args.next().and_then(|id| id.to_str()?.parse().ok());
            } else if arg == SHOW {
                launch.show = true;
            } else if launch.folder.is_none() {
                launch.folder = Some(folder(arg)).filter(|path| path.is_dir());
            }
        }
        launch
    }

    /// 是否優先交給已開啟的視窗。
    pub fn reuses_window(&self) -> bool {
        self.window.is_none() && (self.show || self.folder.is_some())
    }
}

/// 換成完整路徑：接手的視窗有自己的目前資料夾。
fn folder(arg: OsString) -> PathBuf {
    let path = PathBuf::from(unquote(arg));
    std::path::absolute(&path).unwrap_or(path)
}

/// Windows 以 `"C:\"` 傳來磁碟根目錄時，結尾的 `\"` 會被解讀成一個引號，把它換回來。
#[cfg(windows)]
fn unquote(arg: OsString) -> OsString {
    match arg.to_str().and_then(|text| text.strip_suffix('"')) {
        Some(text) => format!(r"{text}\").into(),
        None => arg,
    }
}

#[cfg(not(windows))]
fn unquote(arg: OsString) -> OsString {
    arg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_arguments() {
        let parse = |args: &[&str]| Launch::parse(args.iter().map(OsString::from));
        assert!(!parse(&[]).reuses_window());
        assert!(parse(&[SHOW]).reuses_window());
        assert!(!parse(&["不存在的資料夾"]).reuses_window());
        let restored = parse(&[WINDOW_ARG, "3"]);
        assert!(restored.window == Some(3) && !restored.reuses_window());
        assert_eq!(parse(&[WINDOW_ARG]), Launch::default());
        let here = std::env::current_dir().unwrap();
        assert_eq!(parse(&["src"]).folder, Some(here.join("src")));
    }

    #[cfg(windows)]
    #[test]
    fn accepts_a_quoted_drive() {
        let launch = Launch::parse([OsString::from("C:\"")]);
        assert_eq!(launch.folder, Some(PathBuf::from(r"C:\")));
    }
}
