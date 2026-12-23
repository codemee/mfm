//! 語法上色與配色方案沿用 FEditor 的做法與檔案格式，但不需要安裝 FEditor。
//! 有安裝的話，可以選用它的配色選擇與自訂配色，也會讀取它的自訂語言。
// 斷詞與配色來自和 FEditor 共用的 egui-kit

use std::path::PathBuf;

pub use egui_kit_scheme as scheme;
pub use egui_kit_syntax as syntax;

/// FEditor 的設定資料夾。
pub fn dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.config_dir().join("feditor"))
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
    let own = crate::config::dir().map(|d| d.join("themes"));
    schemes_in(own.into_iter().chain(themes_dir()))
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

/// 自訂語言檔的資料夾：mfm 自己的在前（同一個副檔名以它為準），其次是 FEditor 的。
fn language_dirs() -> Vec<PathBuf> {
    let own = crate::config::dir().map(|d| d.join("syntax"));
    own.into_iter()
        .chain(dir().map(|d| d.join("syntax")))
        .collect()
}

/// 載入自訂語言（內容沒變的檔案不會重複解析）。
pub fn load_languages() {
    syntax::load_user_languages(&language_dirs());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_scheme_choice() {
        let colors = parse_colors("theme = system\nlight_scheme = A B\ndark_scheme = EVA\n");
        assert_eq!(colors.light_scheme, "A B");
        assert_eq!(colors.dark_scheme, "EVA");
        assert_eq!(colors.theme, "system");
    }

    #[test]
    fn earlier_language_folder_wins() {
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
    fn highlights_rust() {
        let language = syntax::language_for_name("main.rs").unwrap();
        let (spans, _) = syntax::highlight_line(language, "let a = 1; // x", Default::default());
        assert!(spans.iter().any(|(_, k)| *k == syntax::Kind::Keyword));
        assert!(spans.iter().any(|(_, k)| *k == syntax::Kind::Comment));
    }
}
