//! 讓系統改用 mfm 開啟資料夾，並能完整還原。
//!
//! 只寫目前使用者的登錄檔（`HKEY_CURRENT_USER`），不需要系統管理員權限，也不更動系統原有的設定；
//! 刪掉這些機碼就回到檔案總管。是否已設定以登錄檔為準，不另外記在設定檔裡。

use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW,
    RegDeleteKeyW, RegDeleteTreeW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegSetKeyValueW,
};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::core::HSTRING;

use crate::i18n::fill;

const CLASSES: &str = r"Software\Classes";

/// `Win+E` 所開啟的項目，較新的 Windows 11 不看這裡（見 `win_e`）；工作列上的檔案總管圖示不經過這裡。
const EXPLORER: &str = r"CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}";

/// 寫在機碼裡的標記，用來認出是 mfm 建立的。
const MARKER: &str = "MfmManaged";

/// 記下原本的預設動作，還原時放回去。
const PREVIOUS: &str = "MfmPrevious";

/// 要接手的動作。
struct Verb {
    class: &'static str,
    name: &'static str,
    arguments: &'static str,
    /// 同時設為這個類別的預設動作。
    default: bool,
}

/// 用標準的 `open`：不論其他程式是要求預設動作，還是指名「開啟」，都會用到。
const VERBS: [Verb; 3] = [
    Verb {
        class: "Directory",
        name: "open",
        arguments: "\"%1\"",
        default: true,
    },
    Verb {
        class: "Drive",
        name: "open",
        arguments: "\"%1\"",
        default: true,
    },
    Verb {
        class: EXPLORER,
        name: "opennewwindow",
        arguments: crate::launch::SHOW,
        default: false,
    },
];

impl Verb {
    fn shell(&self, base: &str) -> String {
        format!(r"{base}\{}\shell", self.class)
    }

    fn key(&self, base: &str) -> String {
        format!(r"{}\{}", self.shell(base), self.name)
    }
}

fn check(code: WIN32_ERROR) -> windows::core::Result<()> {
    if code == ERROR_SUCCESS || code == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(code.into())
    }
}

/// 讀取字串；`name` 為空字串時是機碼的預設值。
fn get(key: &str, name: &str) -> Option<Vec<u16>> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let mut bytes = 0;
    let read = |data: Option<*mut _>, bytes: &mut u32| unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            RRF_RT_REG_SZ,
            None,
            data,
            Some(bytes),
        )
    };
    if read(None, &mut bytes) != ERROR_SUCCESS {
        return None;
    }
    let mut text = vec![0u16; (bytes as usize).div_ceil(2)];
    if read(Some(text.as_mut_ptr().cast()), &mut bytes) != ERROR_SUCCESS {
        return None;
    }
    let end = text.iter().position(|c| *c == 0).unwrap_or(text.len());
    text.truncate(end);
    Some(text)
}

fn set(key: &str, name: &str, value: &[u16]) -> windows::core::Result<()> {
    let value: Vec<u16> = value.iter().copied().chain(Some(0)).collect();
    check(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from(name),
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            (value.len() * 2) as u32,
        )
    })
}

fn unset(key: &str, name: &str) -> windows::core::Result<()> {
    check(unsafe {
        RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name))
    })
}

/// 機碼裡的子機碼與值的數量；不存在時回傳 `None`。
fn contents(key: &str) -> Option<u32> {
    let mut handle = HKEY::default();
    let (mut keys, mut values) = (0, 0);
    unsafe {
        let opened = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            None,
            KEY_READ,
            &mut handle,
        );
        if opened != ERROR_SUCCESS {
            return None;
        }
        let _ = RegQueryInfoKeyW(
            handle,
            None,
            None,
            None,
            Some(&mut keys),
            None,
            None,
            Some(&mut values),
            None,
            None,
            None,
            None,
        );
        let _ = RegCloseKey(handle);
    }
    Some(keys + values)
}

/// 由內往外刪掉空的機碼，到 `base` 為止。
fn prune(base: &str, key: &str) {
    let mut key = key;
    while key.len() > base.len() && contents(key) == Some(0) {
        unsafe {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(key));
        }
        let Some((parent, _)) = key.rsplit_once('\\') else {
            return;
        };
        key = parent;
    }
}

fn is_ours(base: &str, verb: &Verb) -> bool {
    get(&verb.key(base), MARKER).is_some()
}

fn text(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn command(exe: &Path, arguments: &str) -> Vec<u16> {
    let quote = u16::from(b'"');
    let mut line = vec![quote];
    line.extend(exe.as_os_str().encode_wide());
    line.extend([quote, u16::from(b' ')]);
    line.extend(arguments.encode_utf16());
    line
}

fn install(base: &str, exe: &Path) -> Result<(), String> {
    // 先全部檢查過再動手，其他檔案管理員的設定不覆蓋
    for verb in &VERBS {
        let key = verb.key(base);
        if contents(&key).is_some() && !is_ours(base, verb) {
            return Err(fill(
                "資料夾已設定由其他程式開啟，請先在那個程式裡取消：{key}",
                &[("key", format!(r"HKEY_CURRENT_USER\{key}"))],
            ));
        }
    }
    let write = || -> windows::core::Result<()> {
        for verb in &VERBS {
            let (shell, key) = (verb.shell(base), verb.key(base));
            // 標記最先寫，中途失敗時才清得掉
            set(&key, MARKER, &text("1"))?;
            let run = format!(r"{key}\command");
            set(&run, "", &command(exe, verb.arguments))?;
            // 空的值蓋掉系統原本指定的元件，才會執行上面的指令
            set(&run, "DelegateExecute", &[])?;
            if verb.default {
                let old = get(&shell, "").filter(|old| *old != text(verb.name));
                if let Some(old) = old {
                    set(&shell, PREVIOUS, &old)?;
                }
                set(&shell, "", &text(verb.name))?;
            }
        }
        Ok(())
    };
    write().map_err(|error| {
        let _ = remove(base);
        failed(&error)
    })
}

fn remove(base: &str) -> Result<(), String> {
    let mut result = Ok(());
    for verb in VERBS.iter().filter(|verb| is_ours(base, verb)) {
        let (shell, key) = (verb.shell(base), verb.key(base));
        let undo = || -> windows::core::Result<()> {
            if verb.default {
                // 之後又被別的程式改過的話，保留它的設定
                if get(&shell, "") == Some(text(verb.name)) {
                    match get(&shell, PREVIOUS) {
                        Some(old) => set(&shell, "", &old)?,
                        None => unset(&shell, "")?,
                    }
                }
                unset(&shell, PREVIOUS)?;
            }
            check(unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&key)) })
        };
        if let Err(error) = undo() {
            result = Err(failed(&error));
        }
        prune(base, &shell);
    }
    result
}

fn failed(error: &windows::core::Error) -> String {
    fill(
        "無法變更開啟資料夾的程式：{error}",
        &[("error", error.message())],
    )
}

/// 登錄檔裡記的執行檔位置。
fn registered(base: &str) -> Option<PathBuf> {
    let line = get(&format!(r"{}\command", VERBS[0].key(base)), "")?;
    let quote = u16::from(b'"');
    let path = line.strip_prefix(&[quote])?.split(|c| *c == quote).next()?;
    Some(std::ffi::OsString::from_wide(path).into())
}

/// 通知檔案總管重新讀取設定，不必重新登入。
fn refresh() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// 系統是否用 mfm 開啟資料夾；`None` 表示這個系統不支援。
pub fn opens_folders() -> Option<bool> {
    Some(is_ours(CLASSES, &VERBS[0]))
}

/// 改用 mfm 開啟資料夾，或還原。
pub fn set_opens_folders(on: bool) -> Result<(), String> {
    let result = if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        install(CLASSES, &exe)
    } else {
        remove(CLASSES)
    };
    refresh();
    super::win_e::set(is_ours(CLASSES, &VERBS[0]));
    result
}

/// 原本的執行檔已經不在時，改成目前的位置。
///
/// 還在的話不動：電腦上可能有好幾份 mfm，只是執行另一份不該改掉使用者的選擇。
pub fn update_folder_handler() -> Result<(), String> {
    match registered(CLASSES) {
        Some(exe) if is_ours(CLASSES, &VERBS[0]) && !exe.exists() => set_opens_folders(true),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 測試用的位置，不碰真正的設定；結束時刪掉。
    struct Base(String);

    impl Base {
        fn new(name: &str) -> Self {
            Self(format!(r"Software\mfm-test-{name}-{}", std::process::id()))
        }
    }

    impl Drop for Base {
        fn drop(&mut self) {
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(&self.0));
            }
        }
    }

    #[test]
    fn installs_and_leaves_nothing_behind() {
        let base = Base::new("install");
        install(&base.0, Path::new(r"C:\我的 程式\mfm.exe")).unwrap();
        let read = |key: &str, name: &str| {
            get(&format!(r"{}\{key}", base.0), name).map(|v| String::from_utf16(&v).unwrap())
        };
        for class in ["Directory", "Drive"] {
            assert_eq!(read(&format!(r"{class}\shell"), "").unwrap(), "open");
            assert_eq!(
                read(&format!(r"{class}\shell\open\command"), "").unwrap(),
                r#""C:\我的 程式\mfm.exe" "%1""#
            );
        }
        let win_e = format!(r"{EXPLORER}\shell\opennewwindow\command");
        assert_eq!(
            read(&win_e, "").unwrap(),
            r#""C:\我的 程式\mfm.exe" --show"#
        );
        assert_eq!(read(&win_e, "DelegateExecute").unwrap(), "");
        assert_eq!(
            registered(&base.0).unwrap(),
            Path::new(r"C:\我的 程式\mfm.exe")
        );
        // 換位置後再設定一次
        install(&base.0, Path::new(r"D:\mfm.exe")).unwrap();
        assert_eq!(registered(&base.0).unwrap(), Path::new(r"D:\mfm.exe"));
        assert_eq!(read(r"Directory\shell", PREVIOUS), None);
        remove(&base.0).unwrap();
        for class in ["Directory", "Drive", EXPLORER] {
            assert_eq!(contents(&format!(r"{}\{class}", base.0)), None, "{class}");
        }
    }

    #[test]
    fn restores_the_previous_default() {
        let base = Base::new("previous");
        let shell = format!(r"{}\Directory\shell", base.0);
        set(&shell, "", &text("other")).unwrap();
        install(&base.0, Path::new(r"C:\mfm.exe")).unwrap();
        install(&base.0, Path::new(r"C:\mfm.exe")).unwrap();
        assert_eq!(get(&shell, "").unwrap(), text("open"));
        remove(&base.0).unwrap();
        assert_eq!(get(&shell, "").unwrap(), text("other"));
        assert_eq!(contents(&shell), Some(1));
    }

    #[test]
    fn keeps_settings_of_other_programs() {
        let base = Base::new("others");
        // 別的程式接手了 Win+E：什麼都不改
        let key = format!(r"{}\{EXPLORER}\shell\opennewwindow\command", base.0);
        set(&key, "", &text("other.exe")).unwrap();
        assert!(install(&base.0, Path::new(r"C:\mfm.exe")).is_err());
        assert_eq!(contents(&format!(r"{}\Directory", base.0)), None);
        remove(&base.0).unwrap();
        assert_eq!(get(&key, "").unwrap(), text("other.exe"));
    }

    #[test]
    fn keeps_a_default_changed_afterwards() {
        let base = Base::new("changed");
        install(&base.0, Path::new(r"C:\mfm.exe")).unwrap();
        let shell = format!(r"{}\Directory\shell", base.0);
        set(&shell, "", &text("other")).unwrap();
        remove(&base.0).unwrap();
        assert_eq!(get(&shell, "").unwrap(), text("other"));
    }
}
