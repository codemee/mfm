//! 語法上色與配色方案沿用 FEditor 的做法與檔案格式，但不需要安裝 FEditor。
//! 有安裝的話，可以選用它的配色選擇與自訂配色，也會讀取它的自訂語言。
// 斷詞與配色來自和 FEditor 共用的 egui-kit

use std::path::{Path, PathBuf};

pub use egui_kit_scheme as scheme;
pub use egui_kit_syntax as syntax;

use crate::i18n::fill;

/// FEditor 的設定資料夾。
pub fn dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.config_dir().join("feditor"))
}

/// mfm 自己的自訂配色資料夾。
fn own_themes_dir() -> Option<PathBuf> {
    crate::config::dir().map(|d| d.join("themes"))
}

/// FEditor 的自訂配色資料夾。
fn themes_dir() -> Option<PathBuf> {
    dir().map(|d| d.join("themes"))
}

/// `settings.conf` 裡與配色有關的部分。
#[derive(Debug, Default, PartialEq)]
pub struct Colors {
    /// `system`、`light` 或 `dark`。
    pub theme: String,
    pub light_scheme: String,
    pub dark_scheme: String,
}

pub fn parse_colors(text: &str) -> Colors {
    let mut colors = Colors::default();
    for line in text.lines() {
        if let Some((key, value)) = line.split_once('=') {
            let value = value.trim().to_owned();
            match key.trim() {
                "theme" => colors.theme = value,
                "light_scheme" => colors.light_scheme = value,
                "dark_scheme" => colors.dark_scheme = value,
                _ => {}
            }
        }
    }
    colors
}

/// 讀不到設定檔時回傳 `None`（沒有裝 FEditor）。
pub fn colors() -> Option<Colors> {
    let text = std::fs::read_to_string(dir()?.join("settings.conf")).ok()?;
    Some(parse_colors(&text))
}

/// 內建配色加上自訂配色：mfm 自己的 `themes/` 在前（同名以它為準），其次是 FEditor 的。
pub fn schemes() -> Vec<scheme::Scheme> {
    schemes_in(own_themes_dir().into_iter().chain(themes_dir()))
}

/// 「與 FEditor 相同」用的清單：只看 FEditor 的自訂配色，結果才會和它一致。
pub fn feditor_schemes() -> Vec<scheme::Scheme> {
    schemes_in(themes_dir())
}

fn schemes_in(dirs: impl IntoIterator<Item = PathBuf>) -> Vec<scheme::Scheme> {
    let custom: Vec<_> = dirs
        .into_iter()
        .flat_map(|d| scheme::load_custom(&d).0)
        .collect();
    scheme::combined(&custom)
}

/// 自訂語言檔的資料夾：mfm 自己的與 FEditor 的。
fn language_dirs() -> [Option<PathBuf>; 2] {
    [crate::config::dir(), dir()].map(|d| d.map(|d| d.join("syntax")))
}

/// 載入自訂語言（內容沒變的檔案不會重複解析）。mfm 自己的在前，同一個副檔名以它為準。
pub fn load_languages() {
    let dirs: Vec<_> = language_dirs().into_iter().flatten().collect();
    syntax::load_user_languages(&dirs);
}

/// 重讀自訂配色檔與語法檔，回傳無法載入的檔案與原因。
/// `shared` 為 true（沿用 FEditor 的配色）時不會用到 mfm 自己的配色，所以不檢查。
pub fn problems(shared: bool) -> Vec<String> {
    let own = if shared { None } else { own_themes_dir() };
    let mut found = problems_in([own, themes_dir()], |d| scheme::load_custom(d).1);
    found.extend(problems_in(language_dirs(), |d| {
        syntax::load_user_languages(&[d.to_path_buf()])
    }));
    // 上面逐一載入資料夾會換掉整份語言清單，最後要載回完整的
    load_languages();
    found
}

/// `dirs` 依序是 mfm 與 FEditor 的資料夾。訊息只有檔名，FEditor 的要另外註明才知道去哪裡改。
fn problems_in(dirs: [Option<PathBuf>; 2], load: impl Fn(&Path) -> Vec<String>) -> Vec<String> {
    let [own, shared] = dirs.map(|d| d.map(|d| load(&d)).unwrap_or_default());
    let shared = shared
        .into_iter()
        .map(|message| fill("{message}（FEditor 的檔案）", &[("message", message)]));
    own.into_iter().chain(shared).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 語言清單是全域的，會更動它的測試要輪流執行。
    static LANGUAGES: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn reads_scheme_choice() {
        let colors = parse_colors("theme = system\nlight_scheme = A B\ndark_scheme = EVA\n");
        assert_eq!(colors.light_scheme, "A B");
        assert_eq!(colors.dark_scheme, "EVA");
        assert_eq!(colors.theme, "system");
    }

    #[test]
    fn earlier_language_folder_wins() {
        let _lock = LANGUAGES.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("mfm-syntax-{}", std::process::id()));
        let dirs = [root.join("own"), root.join("other")];
        for (dir, name) in dirs.iter().zip(["甲", "乙"]) {
            std::fs::create_dir_all(dir).unwrap();
            let text = format!("name = {name}\nextensions = mfmtest\n");
            std::fs::write(dir.join("a.conf"), text).unwrap();
        }
        syntax::load_user_languages(&dirs);
        let language = syntax::language_for_name("x.mfmtest").unwrap();
        assert_eq!(language.name, "甲");
        // 不存在的資料夾直接略過
        syntax::load_user_languages(&[root.join("none"), dirs[1].clone()]);
        assert_eq!(syntax::language_for_name("x.mfmtest").unwrap().name, "乙");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn earlier_theme_folder_wins() {
        let root = std::env::temp_dir().join(format!("mfm-themes-{}", std::process::id()));
        let dirs = [root.join("own"), root.join("other")];
        for (dir, color) in dirs.iter().zip(["#112233", "#445566"]) {
            std::fs::create_dir_all(dir).unwrap();
            let text = format!("name = mfm-test\nmode = dark\neditor_bg = {color}\n");
            std::fs::write(dir.join("a.conf"), text).unwrap();
        }
        let all = schemes_in(dirs);
        let found = scheme::pick(&all, true, "mfm-test");
        assert_eq!(
            found.get(scheme::Role::EditorBg),
            eframe::egui::Color32::from_rgb(0x11, 0x22, 0x33)
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn broken_themes_are_reported_and_good_ones_still_load() {
        let root = std::env::temp_dir().join(format!("mfm-bad-themes-{}", std::process::id()));
        let dirs = [root.join("own"), root.join("feditor")];
        for dir in &dirs {
            std::fs::create_dir_all(dir).unwrap();
        }
        let write = |dir: &PathBuf, name: &str, text: &str| {
            std::fs::write(dir.join(name), text).unwrap();
        };
        write(&dirs[0], "bad.conf", "name = 壞\ntext = blue\n");
        write(&dirs[0], "good.conf", "name = 好\nmode = dark\n");
        write(&dirs[1], "other.conf", "mode = dark\n");
        let found = problems_in(dirs.clone().map(Some), |d| scheme::load_custom(d).1);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains("bad.conf") && found[0].contains("第 2 行"));
        assert!(!found[0].contains("FEditor"));
        assert!(found[1].contains("other.conf") && found[1].contains("缺少 name"));
        assert!(found[1].contains("FEditor"));
        let all = schemes_in(dirs);
        assert!(all.iter().any(|s| s.name == "好"));
        assert!(!all.iter().any(|s| s.name == "壞"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn broken_languages_are_reported_and_good_ones_still_load() {
        let _lock = LANGUAGES.lock().unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("mfm-bad-syntax-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("bad.conf"),
            "name = 壞\nextensions = x\nfoo = 1\n",
        )
        .unwrap();
        std::fs::write(root.join("good.conf"), "name = 好\nextensions = mfmgood\n").unwrap();
        // 沒有安裝 FEditor，或資料夾不存在，都不算錯誤
        let found = problems_in([Some(root.clone()), Some(root.join("none"))], |d| {
            let messages = syntax::load_user_languages(&[d.to_path_buf()]);
            if d == root {
                assert_eq!(syntax::language_for_name("a.mfmgood").unwrap().name, "好");
            }
            messages
        });
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("bad.conf") && found[0].contains("第 3 行"));
        assert!(found[0].contains("foo"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn highlights_rust() {
        let language = syntax::language_for_name("main.rs").unwrap();
        let (spans, _) = syntax::highlight_line(language, "let a = 1; // x", Default::default());
        assert!(spans.iter().any(|(_, k)| *k == syntax::Kind::Keyword));
        assert!(spans.iter().any(|(_, k)| *k == syntax::Kind::Comment));
    }
}
