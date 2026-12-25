//! 各桌面環境共用的 freedesktop.org 慣例：資料夾位置、檔案類型、網址編碼。

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// 系統的共用資料夾，使用者自己的在前。
pub fn data_dirs() -> Vec<PathBuf> {
    let system = std::env::var_os("XDG_DATA_DIRS")
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut dirs: Vec<PathBuf> = Vec::new();
    let all = directories::BaseDirs::new()
        .map(|dirs| dirs.data_dir().to_path_buf())
        .into_iter()
        .chain(std::env::split_paths(&system))
        // 有些環境變數漏了系統的資料夾
        .chain(["/usr/share".into()]);
    for dir in all {
        // 去掉結尾的斜線才比得出重複
        let dir: PathBuf = dir.components().collect();
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// 在 `PATH` 裡找程式。
pub fn find_program(name: &str) -> Option<PathBuf> {
    if name.contains('/') {
        return Path::new(name).is_file().then(|| name.into());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

/// 路徑以網址的方式編碼，不含 `file://`。
pub fn encode(path: &Path) -> String {
    let mut text = String::new();
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-_.~".contains(&byte) {
            text.push(byte.into());
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }
    text
}

pub fn file_uri(path: &Path) -> String {
    format!("file://{}", encode(path))
}

/// `file://` 網址換成路徑；其他網址回傳 `None`。
pub fn uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.trim().strip_prefix("file://")?;
    // 可能帶有主機名稱：`file://localhost/…`
    let bytes = &rest.as_bytes()[rest.find('/')?..];
    let mut path = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok())
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        path.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    Some(OsString::from_vec(path).into())
}

/// shared-mime-info 的類型資料。
pub struct MimeTypes {
    /// 副檔名（小寫）對應的類型，優先的在前。
    extensions: HashMap<String, Vec<String>>,
    parents: HashMap<String, Vec<String>>,
    /// 類型對應的通用圖示名稱。
    icons: HashMap<String, String>,
}

impl MimeTypes {
    pub fn get() -> &'static Self {
        static TYPES: OnceLock<MimeTypes> = OnceLock::new();
        TYPES.get_or_init(|| {
            let mut types = Self {
                extensions: HashMap::new(),
                parents: HashMap::new(),
                icons: HashMap::new(),
            };
            for dir in data_dirs() {
                let read = |name: &str| {
                    fs::read_to_string(dir.join("mime").join(name)).unwrap_or_default()
                };
                types.add(&read("globs2"), &read("subclasses"), &read("generic-icons"));
            }
            types
        })
    }

    fn add(&mut self, globs: &str, subclasses: &str, icons: &str) {
        // 每行是「權重:類型:*.副檔名」
        for line in globs.lines().filter(|l| !l.starts_with('#')) {
            let mut fields = line.split(':').skip(1);
            if let (Some(mime), Some(glob)) = (fields.next(), fields.next())
                && let Some(extension) = glob.strip_prefix("*.")
            {
                let mimes = self.extensions.entry(extension.to_lowercase()).or_default();
                if !mimes.iter().any(|m| m == mime) {
                    mimes.push(mime.to_owned());
                }
            }
        }
        for (mime, parent) in subclasses.lines().filter_map(|l| l.split_once(' ')) {
            let parents = self.parents.entry(mime.to_owned()).or_default();
            parents.push(parent.to_owned());
        }
        for (mime, icon) in icons.lines().filter_map(|l| l.split_once(':')) {
            self.icons.insert(mime.to_owned(), icon.to_owned());
        }
    }

    pub fn of_extension(&self, extension: &str) -> &[String] {
        self.extensions
            .get(extension)
            .map_or(&[], |mimes| mimes.as_slice())
    }

    /// 檔案的類型，後面接著它所屬的上層類型（例如 Rust 原始碼也是純文字）。
    pub fn of_file(&self, path: &Path) -> Vec<String> {
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let mut mimes = self.of_extension(&extension).to_vec();
        let mut i = 0;
        while i < mimes.len() {
            let mut parents = self.parents.get(&mimes[i]).cloned().unwrap_or_default();
            if mimes[i].starts_with("text/") {
                parents.push("text/plain".into());
            }
            for parent in parents {
                if !mimes.contains(&parent) {
                    mimes.push(parent);
                }
            }
            i += 1;
        }
        mimes
    }

    /// 這種副檔名的圖示名稱，由具體到通用。
    pub fn icon_names(&self, extension: &str) -> Vec<String> {
        let mut names = Vec::new();
        for mime in self.of_extension(extension) {
            names.push(mime.replace('/', "-"));
            names.extend(self.icons.get(mime).cloned());
            if let Some((kind, _)) = mime.split_once('/') {
                names.push(format!("{kind}-x-generic"));
            }
        }
        names.push("text-x-generic".into());
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_round_trip() {
        let path = Path::new("/a/中 文,%25#.txt");
        let uri = file_uri(path);
        assert!(uri.is_ascii() && !uri.contains(['#', ',', ' ']));
        assert_eq!(uri_path(&uri).unwrap(), path);
        assert_eq!(uri_path("file://localhost/a%2").unwrap(), Path::new("/a%2"));
        assert_eq!(uri_path("https://example.com/a"), None);
    }

    #[test]
    fn reads_mime_tables() {
        let mut types = MimeTypes {
            extensions: HashMap::new(),
            parents: HashMap::new(),
            icons: HashMap::new(),
        };
        types.add(
            "# 註解\n50:application/pdf:*.pdf\n50:text/x-c:*.C:cs\n50:a/json:*.json\n",
            "a/json a/js\na/js text/plain\n",
            "a/json:text-x-script\n",
        );
        assert_eq!(types.of_extension("pdf"), ["application/pdf"]);
        assert_eq!(types.of_file(Path::new("x.c")), ["text/x-c", "text/plain"]);
        assert_eq!(
            types.of_file(Path::new("x.JSON")),
            ["a/json", "a/js", "text/plain"]
        );
        assert_eq!(
            types.icon_names("json"),
            ["a-json", "text-x-script", "a-x-generic", "text-x-generic"]
        );
        assert!(types.of_file(Path::new("沒有副檔名")).is_empty());
    }
}
