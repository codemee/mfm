//! 開啟檔案、挑選應用程式，以及請系統的檔案管理員、終端機幫忙。

use std::collections::HashMap;
use std::ffi::{CStr, CString, OsString, c_char};
use std::fs;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{Fd, OwnedObjectPath, Value};

use super::dialogs;
use super::xdg::{MimeTypes, data_dirs, file_uri, find_program};
use crate::i18n::{fill, t};
use crate::platform::transfer::display_name;

unsafe extern "C" {
    fn dgettext(domain: *const c_char, text: *const c_char) -> *const c_char;
    fn bind_textdomain_codeset(domain: *const c_char, codeset: *const c_char) -> *const c_char;
}

/// 讓系統的翻譯依使用者的語言運作；要在主執行緒、其他執行緒啟動之前呼叫。
pub fn init() {
    // SAFETY: 空字串代表使用環境變數的設定
    unsafe { libc::setlocale(libc::LC_MESSAGES, c"".as_ptr()) };
}

/// 查詢系統的翻譯。
fn translate(domain: &str, text: &str) -> Option<String> {
    let (domain, text) = (CString::new(domain).ok()?, CString::new(text).ok()?);
    // SAFETY: 傳入的都是有效的字串；結果由系統保存，立刻複製出來
    let found = unsafe {
        bind_textdomain_codeset(domain.as_ptr(), c"UTF-8".as_ptr());
        CStr::from_ptr(dgettext(domain.as_ptr(), text.as_ptr()))
    };
    Some(found.to_str().ok()?.to_owned())
}

/// 執行後不等待；`failed` 在程式無法啟動或回報失敗時呼叫。
fn start(mut command: Command, failed: impl FnOnce() + Send + 'static) {
    // 獨立的行程群組：從終端機執行 mfm 時，按 Ctrl+C 不會一起關掉
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    std::thread::spawn(move || {
        if !command.status().is_ok_and(|status| status.success()) {
            failed();
        }
    });
}

/// 用預設的應用程式開啟。
pub fn open(path: &Path) {
    let mut command = Command::new("xdg-open");
    command.arg(path);
    let name = display_name(path);
    start(command, move || {
        dialogs::message(
            fill("無法打開「{name}」", &[("name", name)]),
            t("沒有可以打開它的應用程式，或檔案已經不存在。").to_owned(),
        );
    });
}

/// 可以打開檔案的應用程式。
#[derive(Clone, Debug, PartialEq)]
pub struct Application {
    pub name: String,
    pub icon: Option<String>,
    exec: String,
    path: PathBuf,
    /// 不列在選單裡，只有設為預設時才用得到。
    hidden: bool,
}

impl Application {
    fn load(path: PathBuf) -> Option<Self> {
        let locale = sys_locale::get_locale().unwrap_or_default();
        Self::parse(&fs::read_to_string(&path).ok()?, path, &locale)
    }

    fn parse(text: &str, path: PathBuf, locale: &str) -> Option<Self> {
        let keys: HashMap<&str, &str> = text
            .lines()
            .skip_while(|line| line.trim() != "[Desktop Entry]")
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.trim(), value.trim()))
            .collect();
        let yes = |key: &str| keys.get(key) == Some(&"true");
        let missing = keys
            .get("TryExec")
            .is_some_and(|program| find_program(program).is_none());
        // 需要終端機的程式沒有共通的開啟方式
        if keys.get("Type") != Some(&"Application") || yes("Hidden") || yes("Terminal") || missing {
            return None;
        }
        // 語言可能寫成 `zh_TW` 或 `zh`
        let locale = locale.replace('-', "_");
        let language = locale.split('_').next().unwrap_or_default();
        let name = [format!("Name[{locale}]"), format!("Name[{language}]")]
            .iter()
            .find_map(|key| keys.get(key.as_str()))
            .or_else(|| keys.get("Name"))?;
        // Ubuntu 把翻譯放在語言套件裡，檔案裡只有英文
        let name = keys
            .get("X-Ubuntu-Gettext-Domain")
            .filter(|_| keys.get("Name") == Some(name))
            .and_then(|domain| translate(domain, name))
            .unwrap_or_else(|| (*name).to_owned());
        Some(Self {
            name,
            icon: keys.get("Icon").map(|icon| (*icon).to_owned()),
            exec: (*keys.get("Exec")?).to_owned(),
            path,
            hidden: yes("NoDisplay"),
        })
    }

    /// 用這個應用程式打開。
    pub fn open(&self, paths: &[PathBuf]) {
        for words in self.commands(paths) {
            let Some((program, args)) = words.split_first() else {
                continue;
            };
            let mut command = Command::new(program);
            command.args(args);
            if let Some(folder) = paths.first().and_then(|p| p.parent()) {
                command.current_dir(folder);
            }
            let name = self.name.clone();
            // 使用中途結束的程式也可能回報失敗，只有找不到程式才算
            let missing = !find_program(&program.to_string_lossy()).is_some_and(|p| p.is_file());
            start(command, move || {
                if missing {
                    dialogs::message(
                        fill("無法用「{name}」打開", &[("name", name)]),
                        t("找不到這個應用程式。").to_owned(),
                    );
                }
            });
        }
    }

    /// 展開 `Exec` 裡的代號。一次只接受一個檔案的程式，每個檔案各執行一次。
    fn commands(&self, paths: &[PathBuf]) -> Vec<Vec<OsString>> {
        let words = split_words(&self.exec);
        let has = |codes: [&str; 2]| words.iter().any(|w| codes.iter().any(|c| w.contains(c)));
        let expand = |paths: &[PathBuf]| -> Vec<OsString> {
            let mut result = Vec::new();
            for word in &words {
                match word.as_str() {
                    "%F" | "%f" => result.extend(paths.iter().map(|p| p.into())),
                    "%U" | "%u" => result.extend(paths.iter().map(|p| file_uri(p).into())),
                    "%i" => {
                        if let Some(icon) = &self.icon {
                            result.extend(["--icon".into(), icon.into()]);
                        }
                    }
                    "%c" => result.push(self.name.clone().into()),
                    "%k" => result.push(self.path.clone().into()),
                    // 已經廢止的代號
                    "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
                    _ => {
                        let first = paths.first().map(|p| p.as_path());
                        result.push(expand_inside(word, first));
                    }
                }
            }
            result
        };
        if has(["%F", "%U"]) {
            vec![expand(paths)]
        } else if has(["%f", "%u"]) {
            paths
                .iter()
                .map(|path| expand(std::slice::from_ref(path)))
                .collect()
        } else {
            // 沒寫代號的程式，檔案接在最後面
            let mut words = expand(paths);
            words.extend(paths.iter().map(|p| p.into()));
            vec![words]
        }
    }
}

/// 代號夾在文字裡，例如 `--file=%f`；`%%` 是百分比符號。
fn expand_inside(word: &str, path: Option<&Path>) -> OsString {
    let mut result = OsString::new();
    let mut rest = word;
    while let Some(at) = rest.find('%') {
        result.push(&rest[..at]);
        let mut following = rest[at + 1..].chars();
        match (following.next(), path) {
            (Some('%'), _) => result.push("%"),
            (Some('f' | 'F'), Some(path)) => result.push(path),
            (Some('u' | 'U'), Some(path)) => result.push(file_uri(path)),
            _ => {}
        }
        rest = following.as_str();
    }
    result.push(rest);
    result
}

/// 依規格切開參數：雙引號裡的空白不切，反斜線讓下一個字元失去作用。
fn split_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quoted = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                word.get_or_insert_default();
            }
            '\\' => word.get_or_insert_default().extend(chars.next()),
            c if c.is_whitespace() && !quoted => words.extend(word.take()),
            c => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

/// 一個 `mimeapps.list` 或 `mimeinfo.cache`：區段、類型、應用程式。
pub(super) type Associations = HashMap<String, HashMap<String, Vec<String>>>;

fn parse_associations(text: &str) -> Associations {
    let mut sections = Associations::new();
    let mut section = String::new();
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.to_owned();
        } else if let Some((mime, apps)) = line.split_once('=') {
            let apps = apps.split(';').map(str::trim).filter(|a| !a.is_empty());
            let types = sections.entry(section.clone()).or_default();
            types
                .entry(mime.trim().to_owned())
                .or_default()
                .extend(apps.map(str::to_owned));
        }
    }
    sections
}

/// 優先順序由高到低的設定，最後是各應用程式自己宣告的類型。
pub(super) fn associations() -> Vec<Associations> {
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let mut names: Vec<String> = desktops
        .split(':')
        .filter(|d| !d.is_empty())
        .map(|d| format!("{}-mimeapps.list", d.to_lowercase()))
        .collect();
    names.push("mimeapps.list".into());
    let config = directories::BaseDirs::new().map(|dirs| dirs.config_dir().to_path_buf());
    let system = std::env::var_os("XDG_CONFIG_DIRS").unwrap_or_else(|| "/etc/xdg".into());
    let applications: Vec<PathBuf> = data_dirs().iter().map(|d| d.join("applications")).collect();
    let settings = config
        .into_iter()
        .chain(std::env::split_paths(&system))
        .chain(applications.iter().cloned())
        .flat_map(|dir| names.iter().map(move |n| dir.join(n)).collect::<Vec<_>>());
    let caches = applications.iter().map(|dir| dir.join("mimeinfo.cache"));
    settings
        .chain(caches)
        .filter_map(|file| fs::read_to_string(file).ok())
        .map(|text| parse_associations(&text))
        .collect()
}

/// 可以開啟這種類型的應用程式代號，以及使用者指定的預設；依優先順序排列。
pub(super) fn candidates(all: &[Associations], mimes: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut defaults, mut apps) = (Vec::new(), Vec::new());
    for mime in mimes {
        let mut removed: Vec<&String> = Vec::new();
        for list in all {
            let get = |section: &str| list.get(section).and_then(|s| s.get(mime));
            let chosen = get("Default Applications").into_iter().flatten();
            defaults.extend(chosen.cloned());
            let added = ["Added Associations", "MIME Cache"].map(get);
            for id in added.into_iter().flatten().flatten() {
                if !removed.contains(&id) && !apps.contains(id) {
                    apps.push(id.clone());
                }
            }
            removed.extend(get("Removed Associations").into_iter().flatten());
        }
    }
    (defaults, apps)
}

fn find_application(id: &str) -> Option<Application> {
    // 子資料夾裡的檔案，代號以 `-` 代替 `/`
    let names = [id.to_owned(), id.replacen('-', "/", 1)];
    data_dirs().iter().find_map(|dir| {
        let files = names.iter().map(|n| dir.join("applications").join(n));
        files
            .into_iter()
            .find(|f| f.is_file())
            .and_then(Application::load)
    })
}

/// 沒有副檔名的檔案，看開頭是不是文字。
fn mime_types(path: &Path) -> Vec<String> {
    let mut mimes = MimeTypes::get().of_file(path);
    if mimes.is_empty() {
        let mut start = Vec::new();
        let read = fs::File::open(path).and_then(|f| f.take(4096).read_to_end(&mut start));
        let text = match std::str::from_utf8(&start) {
            Ok(_) => true,
            // 最後一個字可能剛好被切斷
            Err(e) => e.error_len().is_none(),
        };
        if read.is_ok() && text && !start.contains(&0) {
            mimes.push("text/plain".into());
        }
    }
    mimes.push("application/octet-stream".into());
    mimes
}

/// 可以打開所有選取檔案的應用程式，預設的排第一。第二個值表示第一個是不是預設。
pub fn applications(paths: &[PathBuf]) -> (Vec<Application>, bool) {
    /// 選取很多檔案時，只看前幾個就足以決定清單。
    const CHECKED: usize = 20;
    let all = associations();
    let mut found: Option<(Vec<String>, Vec<String>)> = None;
    for path in paths.iter().take(CHECKED) {
        let (defaults, apps) = candidates(&all, &mime_types(path));
        match &mut found {
            Some((_, common)) => common.retain(|id| apps.contains(id) || defaults.contains(id)),
            None => {
                let mut ids = defaults.clone();
                ids.extend(apps);
                found = Some((defaults, ids));
            }
        }
    }
    let (defaults, ids) = found.unwrap_or_default();
    let mut default = None;
    let mut apps: Vec<Application> = Vec::new();
    for id in ids {
        let Some(app) = find_application(&id) else {
            continue;
        };
        if apps.iter().any(|a| a.path == app.path) {
            continue;
        }
        if default.is_none() && defaults.contains(&id) {
            default = Some(app.clone());
            apps.push(app);
        } else if !app.hidden {
            apps.push(app);
        }
    }
    let has_default = default.is_some() && apps.first() == default.as_ref();
    // 預設以外的依名稱排序
    let rest = apps.get_mut(usize::from(has_default)..).unwrap_or_default();
    rest.sort_by(|a, b| crate::fs::natural_cmp(&a.name, &b.name));
    (apps, has_default)
}

/// 連線要一直留著：關閉時，系統會把這條連線要求的視窗一起關掉。
pub(super) fn bus() -> zbus::Result<&'static Connection> {
    static BUS: OnceLock<Connection> = OnceLock::new();
    if let Some(bus) = BUS.get() {
        return Ok(bus);
    }
    let bus = Connection::session()?;
    Ok(BUS.get_or_init(|| bus))
}

/// 呼叫系統檔案管理員的共通介面。
fn file_manager(method: &'static str, paths: Vec<PathBuf>, fallback: Option<PathBuf>) {
    std::thread::spawn(move || {
        let uris: Vec<String> = paths.iter().map(|p| file_uri(p)).collect();
        let call = || -> zbus::Result<()> {
            let proxy = Proxy::new(
                bus()?,
                "org.freedesktop.FileManager1",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1",
            )?;
            proxy.call_method(method, &(uris, ""))?;
            Ok(())
        };
        if let Err(error) = call() {
            match fallback {
                Some(path) => open(&path),
                None => {
                    dialogs::message(t("系統的檔案管理員沒有回應").to_owned(), error.to_string())
                }
            }
        }
    });
}

/// 在系統的檔案管理員裡選取這些項目。
pub fn reveal(paths: Vec<PathBuf>) {
    let folder = paths.first().and_then(|p| p.parent()).map(Into::into);
    file_manager("ShowItems", paths, folder);
}

/// 用系統的檔案管理員打開資料夾。
pub fn browse(paths: Vec<PathBuf>) {
    let first = paths.first().cloned();
    file_manager("ShowFolders", paths, first);
}

/// 系統檔案管理員的內容（屬性）視窗。
pub fn properties(paths: Vec<PathBuf>) {
    file_manager("ShowItemProperties", paths, None);
}

/// 由系統的視窗讓使用者挑應用程式。
pub fn choose_application(path: PathBuf) {
    std::thread::spawn(move || {
        let call = || -> zbus::Result<()> {
            let file = fs::File::open(&path).map_err(|e| zbus::Error::InputOutput(e.into()))?;
            let proxy = Proxy::new(
                bus()?,
                "org.freedesktop.portal.Desktop",
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.OpenURI",
            )?;
            let options = HashMap::from([("ask", Value::from(true))]);
            let _: OwnedObjectPath = proxy.call("OpenFile", &("", Fd::from(&file), options))?;
            Ok(())
        };
        if let Err(error) = call() {
            let name = display_name(&path);
            let title = fill("無法打開「{name}」", &[("name", name)]);
            dialogs::message(title, error.to_string());
        }
    });
}

/// 在這個資料夾打開終端機。
pub fn terminal(folder: &Path) {
    /// 依序嘗試；不看目前資料夾的程式要用參數指定。
    const TERMINALS: [(&str, &[&str]); 9] = [
        ("xdg-terminal-exec", &[]),
        ("ptyxis", &["--new-window", "--working-directory"]),
        ("gnome-terminal", &["--working-directory"]),
        ("kgx", &["--working-directory"]),
        ("konsole", &["--workdir"]),
        ("xfce4-terminal", &["--working-directory"]),
        ("mate-terminal", &["--working-directory"]),
        ("x-terminal-emulator", &[]),
        ("xterm", &[]),
    ];
    let found = TERMINALS
        .iter()
        .find_map(|(name, args)| Some((find_program(name)?, args)));
    let Some((program, args)) = found else {
        let detail = t("找不到終端機程式。").to_owned();
        return dialogs::message(t("無法打開終端機").to_owned(), detail);
    };
    let mut command = Command::new(program);
    command.args(*args).current_dir(folder);
    if !args.is_empty() {
        command.arg(folder);
    }
    start(command, || {});
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(exec: &str) -> Application {
        let text = format!(
            "[Desktop Entry]\nType=Application\nName=Editor\nName[zh_TW]=編輯器\n\
             Exec={exec}\nIcon=edit\n\n[Desktop Action new]\nName=New\nExec=other\n"
        );
        Application::parse(&text, "/x.desktop".into(), "zh-TW").unwrap()
    }

    fn expand(exec: &str) -> Vec<Vec<OsString>> {
        app(exec).commands(&["/a b".into(), "/中".into()])
    }

    #[test]
    fn expands_commands() {
        assert_eq!(app("x").name, "編輯器");
        assert_eq!(expand("x %F"), [["x", "/a b", "/中"]]);
        assert_eq!(expand("x -n %f"), [["x", "-n", "/a b"], ["x", "-n", "/中"]]);
        assert_eq!(
            expand("x %U"),
            [["x", "file:///a%20b", "file:///%E4%B8%AD"]]
        );
        assert_eq!(expand("x"), [["x", "/a b", "/中"]]);
        assert_eq!(
            expand(r#""/opt/my app/x" --f=%f"#)[0],
            ["/opt/my app/x", "--f=/a b"]
        );
        assert_eq!(
            expand("env A=100%% x %i %c %F")[0][1..6],
            ["A=100%", "x", "--icon", "edit", "編輯器"]
        );
    }

    #[test]
    fn skips_unusable_applications() {
        let parse = |line: &str| {
            let text = format!("[Desktop Entry]\nType=Application\nName=A\nExec=a\n{line}\n");
            Application::parse(&text, "/x.desktop".into(), "en-US")
        };
        assert!(!parse("").unwrap().hidden);
        assert!(parse("NoDisplay=true").unwrap().hidden);
        for line in ["Terminal=true", "Hidden=true", "TryExec=mfm-沒有這個程式"] {
            assert_eq!(parse(line), None);
        }
    }

    #[test]
    fn settings_override_the_cache() {
        let user = parse_associations(
            "[Default Applications]\nimage/png=mine.desktop;\n\
             [Removed Associations]\nimage/png=bad.desktop;\n",
        );
        let cache = parse_associations("[MIME Cache]\nimage/png=bad.desktop;good.desktop;\n");
        let (defaults, apps) = candidates(&[user, cache], &["image/png".into()]);
        assert_eq!(defaults, ["mine.desktop"]);
        assert_eq!(apps, ["good.desktop"]);
    }

    #[test]
    fn text_without_an_extension_is_recognised() {
        let dir = std::env::temp_dir().join(format!("mfm-mime-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("說明"), "內容").unwrap();
        fs::write(dir.join("資料"), [0, 1, 2]).unwrap();
        assert_eq!(mime_types(&dir.join("說明"))[0], "text/plain");
        assert_eq!(mime_types(&dir.join("資料")), ["application/octet-stream"]);
        fs::remove_dir_all(dir).unwrap();
    }
}
