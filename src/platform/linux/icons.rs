//! 檔案圖示：依照 freedesktop.org 的圖示主題規格，使用桌面目前的主題。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use image::RgbaImage;

use super::xdg::{MimeTypes, data_dirs};
use super::{Pixels, places};

/// 清單圖示的像素數（兩倍解析度的螢幕上 16 點）。
const ICON: usize = 32;
/// 大圖示的最大邊長；主題通常沒有更大的。
const LARGEST: usize = 256;

struct Folder {
    path: String,
    /// 圖示的像素數；向量圖為 `None`。
    pixels: Option<u32>,
}

struct Theme {
    name: String,
    folders: Vec<Folder>,
}

/// 目前的主題，接著是它繼承的主題。
fn themes() -> &'static [Theme] {
    static THEMES: OnceLock<Vec<Theme>> = OnceLock::new();
    THEMES.get_or_init(|| {
        let mut names: Vec<String> = current_theme().into_iter().collect();
        names.extend(["Adwaita".into(), "breeze".into(), "hicolor".into()]);
        let mut themes: Vec<Theme> = Vec::new();
        let mut i = 0;
        while i < names.len() {
            let name = names[i].clone();
            i += 1;
            if themes.iter().any(|t| t.name == name) {
                continue;
            }
            let index = icon_dirs()
                .iter()
                .find_map(|d| fs::read_to_string(d.join(&name).join("index.theme")).ok());
            if let Some((folders, parents)) = index.as_deref().map(parse_theme) {
                themes.push(Theme { name, folders });
                names.splice(i..i, parents);
            }
        }
        themes
    })
}

/// 桌面環境的設定。
pub fn setting(schema: &str, key: &str) -> Option<String> {
    // Homebrew 等另外安裝的 gsettings 讀不到系統的設定，只會回傳預設值
    let system = Path::new("/usr/bin/gsettings");
    let program = if system.is_file() {
        system
    } else {
        Path::new("gsettings")
    };
    let output = Command::new(program)
        .args(["get", schema, key])
        .output()
        .ok()?;
    let value = String::from_utf8(output.stdout).ok()?;
    let value = value.trim().trim_matches('\'');
    (!value.is_empty()).then(|| value.to_owned())
}

fn current_theme() -> Option<String> {
    setting("org.gnome.desktop.interface", "icon-theme")
}

/// 系統設定的視窗按鈕位置。其他桌面不使用這個設定，讀到的只是預設值。
pub fn button_layout() -> Option<String> {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").ok()?;
    let gnome = desktop.split(':').any(|d| d.eq_ignore_ascii_case("gnome"));
    let layout = || setting("org.gnome.desktop.wm.preferences", "button-layout");
    gnome.then(layout).flatten()
}

/// 主題的視窗按鈕圖示，例如 `window-close`。只有透明度有意義，顏色由呼叫端決定。
pub fn caption_icon(name: &str, size: usize) -> Option<Pixels> {
    let mut image = read(&find(&format!("{name}-symbolic"), size)?, size)?;
    for pixel in image.pixels_mut() {
        pixel.0 = [255, 255, 255, pixel.0[3]];
    }
    Some(raw(image))
}

fn icon_dirs() -> &'static [PathBuf] {
    static DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    DIRS.get_or_init(|| data_dirs().iter().map(|d| d.join("icons")).collect())
}

/// 主題裡的資料夾與它繼承的主題。
fn parse_theme(index: &str) -> (Vec<Folder>, Vec<String>) {
    let mut sections: HashMap<&str, HashMap<&str, &str>> = HashMap::new();
    let mut section = "";
    for line in index.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name;
        } else if let Some((key, value)) = line.split_once('=') {
            let keys = sections.entry(section).or_default();
            keys.insert(key.trim(), value.trim());
        }
    }
    let list = |key: &str| -> Vec<String> {
        let value = sections.get("Icon Theme").and_then(|s| s.get(key));
        let items = value.into_iter().flat_map(|v| v.split(','));
        items
            .map(|i| i.trim().to_owned())
            .filter(|i| !i.is_empty())
            .collect()
    };
    let mut paths = list("Directories");
    paths.extend(list("ScaledDirectories"));
    let folders = paths.into_iter().filter_map(|path| {
        let keys = sections.get(path.as_str())?;
        let number = |key: &str| keys.get(key).and_then(|v| v.parse::<u32>().ok());
        let pixels = number("Size")? * number("Scale").unwrap_or(1);
        let scalable = keys.get("Type") == Some(&"Scalable");
        Some(Folder {
            path,
            pixels: (!scalable).then_some(pixels),
        })
    });
    (folders.collect(), list("Inherits"))
}

/// 找出最適合 `size` 像素的圖檔：同一個主題裡，夠大的取最小，都不夠大就取最大。
fn find(name: &str, size: usize) -> Option<PathBuf> {
    let size = size as u32;
    for theme in themes() {
        let found = icon_dirs()
            .iter()
            .flat_map(|dir| theme.folders.iter().map(move |f| (dir, f)))
            .flat_map(|(dir, folder)| {
                let base = dir.join(&theme.name).join(&folder.path);
                let pixels = folder.pixels;
                ["png", "svg"].map(|e| (pixels, base.join(format!("{name}.{e}"))))
            })
            .filter(|(_, path)| path.is_file())
            .min_by_key(|(pixels, path)| {
                let vector = path.extension().is_some_and(|e| e == "svg");
                let pixels = if vector { size } else { pixels.unwrap_or(size) };
                (pixels < size, pixels.abs_diff(size), vector)
            });
        if let Some((_, path)) = found {
            return Some(path);
        }
    }
    ["png", "svg"].iter().find_map(|extension| {
        let path = Path::new("/usr/share/pixmaps").join(format!("{name}.{extension}"));
        path.is_file().then_some(path)
    })
}

fn read(path: &Path, size: usize) -> Option<RgbaImage> {
    if path.extension().is_some_and(|e| e == "svg") {
        return read_svg(path, size);
    }
    let image = image::open(path).ok()?;
    let limit = size as u32;
    let image = if image.width() > limit || image.height() > limit {
        image.resize(limit, limit, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    Some(image.into_rgba8())
}

fn read_svg(path: &Path, size: usize) -> Option<RgbaImage> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(&fs::read(path).ok()?, &usvg::Options::default()).ok()?;
    let bounds = tree.size();
    let scale = size as f32 / bounds.width().max(bounds.height());
    let mut pixmap = tiny_skia::Pixmap::new(size as u32, size as u32)?;
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let pixels = pixmap.pixels().iter().flat_map(|p| {
        let c = p.demultiply();
        [c.red(), c.green(), c.blue(), c.alpha()]
    });
    RgbaImage::from_raw(size as u32, size as u32, pixels.collect())
}

/// 依序找第一個有的圖示。
fn load(names: &[String], size: usize) -> Option<RgbaImage> {
    names.iter().find_map(|name| read(&find(name, size)?, size))
}

/// 應用程式的圖示：主題裡的名稱，或圖檔的完整路徑。
pub fn application(icon: &str, size: usize) -> Option<Pixels> {
    let path = Path::new(icon);
    if path.is_absolute() {
        read(path, size).map(raw)
    } else {
        load(&[icon.to_owned()], size).map(raw)
    }
}

fn raw(image: RgbaImage) -> Pixels {
    let (width, height) = image.dimensions();
    (width as usize, height as usize, image.into_raw())
}

fn names(path: &Path, is_dir: bool) -> Vec<String> {
    if is_dir {
        return vec!["folder".into(), "inode-directory".into()];
    }
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    MimeTypes::get().icon_names(&extension)
}

/// 清單用的圖示，只看副檔名。
pub fn file_icon(path: &Path, is_dir: bool) -> Option<Pixels> {
    load(&names(path, is_dir), ICON).map(raw)
}

/// 檔案類型的大圖示，不讀取內容。
pub fn large_icon(path: &Path, size: usize) -> Option<image::DynamicImage> {
    let names = if path.is_dir() {
        folder_names(path)
    } else {
        names(path, false)
    };
    load(&names, size.min(LARGEST)).map(Into::into)
}

/// 「下載」「圖片」等資料夾有自己的圖示。
fn folder_names(path: &Path) -> Vec<String> {
    let mut found: Vec<String> = places::icon(path).map(Into::into).into_iter().collect();
    found.extend(names(path, true));
    found
}

/// 垃圾桶的圖示。
pub fn trash_icon(full: bool) -> Option<Pixels> {
    let mut names = vec!["user-trash".to_owned()];
    if full {
        names.insert(0, "user-trash-full".to_owned());
    }
    load(&names, ICON).map(raw)
}

/// 側邊欄顯示的名稱與圖示。
pub fn shell_info(path: &Path) -> Option<(String, Option<Pixels>)> {
    let icon = load(&folder_names(path), ICON).map(raw);
    Some((places::name(path)?, icon))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_an_index() {
        let (folders, parents) = parse_theme(
            "[Icon Theme]\nName=X\nInherits=A,B\nDirectories=16/m,s/m,missing\n\
             ScaledDirectories=16@2/m\n\n[16/m]\nSize=16\nType=Fixed\n\
             [16@2/m]\nSize=16\nScale=2\n[s/m]\nSize=64\nType=Scalable\n",
        );
        assert_eq!(parents, ["A", "B"]);
        let found: Vec<_> = folders.iter().map(|f| (&*f.path, f.pixels)).collect();
        assert_eq!(
            found,
            [("16/m", Some(16)), ("s/m", None), ("16@2/m", Some(32))]
        );
    }

    /// 測試機器可能沒有安裝任何圖示主題，只檢查有圖示時的格式。
    #[test]
    fn icons_have_the_right_size() {
        for (path, is_dir) in [("a.png", false), ("a.沒有", false), ("folder", true)] {
            if let Some((width, height, pixels)) = file_icon(Path::new(path), is_dir) {
                assert!(width <= ICON && height <= ICON);
                assert_eq!(pixels.len(), width * height * 4);
            }
        }
    }
}
