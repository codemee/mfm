//! 預覽窗格：圖片、語法上色的文字，其他類型用系統縮圖，下方列出檔案資訊。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, SystemTime};

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Color32, FontId, Rect, TextureHandle, Ui, pos2, vec2};

use crate::feditor::{self, scheme::Role, syntax};
use crate::fs::{self, Entry};
use crate::i18n::{fill, t};
use crate::platform::{self, Shortcut, tip};
use crate::settings::Prefs;
use crate::tab::Tab;
use crate::theme::{Icon, icon_button};
use crate::thumbs;
use crate::views::details::{format_size, format_time, kind};

/// 文字預覽最多讀取的位元組數。
const TEXT_LIMIT: u64 = 64 * 1024;
const FONT_SIZE: f32 = 12.5;

/// 單純的底色選項：（代號, 名稱, 顏色）。
const BACKGROUNDS: [(&str, &str, Color32); 4] = [
    ("bg:white", "白色", Color32::WHITE),
    ("bg:gray", "灰色", Color32::from_gray(128)),
    ("bg:black", "黑色", Color32::BLACK),
    (
        "bg:checker",
        "棋盤格（看透明圖片）",
        Color32::from_gray(235),
    ),
];

/// 預覽內容實際使用的顏色。
struct Palette {
    /// `None` 表示沿用窗格底色。
    background: Option<Color32>,
    checker: bool,
    dark: bool,
    /// 依 [`syntax::Kind`] 的順序。
    syntax: [Color32; 7],
}

/// `choice` 是底色設定：空字串跟隨配色，或 [`BACKGROUNDS`] 的代號。
fn palette(choice: &str, system_dark: bool, prefs: &Prefs) -> Palette {
    let colors = prefs.colors();
    match BACKGROUNDS.iter().find(|b| b.0 == choice) {
        Some(&(id, _, color)) => {
            let dark = id == "bg:black" || id == "bg:gray";
            Palette {
                background: Some(color),
                checker: id == "bg:checker",
                dark,
                syntax: colors.scheme(dark).syntax_colors(),
            }
        }
        None => {
            let scheme = colors.scheme(system_dark);
            Palette {
                // 沒有用配色時沿用窗格底色
                background: colors
                    .applies(system_dark)
                    .then(|| scheme.get(Role::EditorBg)),
                checker: false,
                dark: system_dark,
                syntax: scheme.syntax_colors(),
            }
        }
    }
}
/// 逐行分詞後組成上色的排版工作。
fn highlight(text: &str, name: &str, colors: &[Color32; 7]) -> LayoutJob {
    let language = syntax::language_for_name(name);
    let mut job = LayoutJob::default();
    let format = |color| TextFormat::simple(FontId::monospace(FONT_SIZE), color);
    let mut state = syntax::State::default();
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        let spans = match language {
            Some(language) => {
                let (spans, next) = syntax::highlight_line(language, body, state);
                state = next;
                spans
            }
            None => Vec::new(),
        };
        // 分詞回傳的是字元位置，排版需要位元組位置
        let offsets: Vec<usize> = body
            .char_indices()
            .map(|(i, _)| i)
            .chain([body.len()])
            .collect();
        let at = |i: usize| offsets[i.min(offsets.len() - 1)];
        let mut done = 0;
        for (range, kind) in spans {
            let (start, end) = (at(range.start).max(done), at(range.end));
            if end <= start {
                continue;
            }
            job.append(&body[done..start], 0.0, format(colors[0]));
            job.append(&body[start..end], 0.0, format(colors[kind as usize]));
            done = end;
        }
        job.append(&body[done..], 0.0, format(colors[0]));
        if line.ends_with('\n') {
            job.append("\n", 0.0, format(colors[0]));
        }
    }
    job
}

/// 只能顯示檔案圖示的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    Empty,
    OnlineOnly,
    Failed,
}

impl Reason {
    fn text(self) -> &'static str {
        match self {
            Self::Empty => t("檔案是空的"),
            Self::OnlineOnly => t("尚未下載，不會為了預覽而下載"),
            Self::Failed => t("無法產生預覽"),
        }
    }
}

enum Loaded {
    Image(Option<platform::Pixels>, Option<Reason>),
    Text { text: String, truncated: bool },
}

#[derive(Default)]
enum Content {
    #[default]
    Loading,
    Image(Option<TextureHandle>, Option<Reason>),
    Text {
        text: String,
        truncated: bool,
        /// 上色後的結果；換配色時清掉。
        job: Option<LayoutJob>,
    },
}

/// 背景計算資料夾大小；不再需要時自動中止。
struct Sizing {
    key: Vec<PathBuf>,
    bytes: Arc<AtomicU64>,
    files: Arc<AtomicU64>,
    done: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Sizing {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// 累計 `folders` 底下所有檔案。不跟隨連結，避免重複計算或繞圈。
fn walk(mut folders: Vec<PathBuf>, bytes: &AtomicU64, files: &AtomicU64, cancel: &AtomicBool) {
    while let Some(folder) = folders.pop() {
        let Ok(items) = std::fs::read_dir(folder) else {
            continue;
        };
        for item in items.flatten() {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let Ok(meta) = item.metadata() else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                folders.push(item.path());
            } else {
                bytes.fetch_add(meta.len(), Ordering::Relaxed);
                files.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

impl Sizing {
    fn start(ctx: &egui::Context, selected: &[&Entry]) -> Self {
        let key: Vec<PathBuf> = selected.iter().map(|e| e.path.clone()).collect();
        let plain = selected.iter().filter(|e| !e.is_dir);
        let bytes = Arc::new(AtomicU64::new(plain.clone().map(|e| e.size).sum()));
        let files = Arc::new(AtomicU64::new(plain.count() as u64));
        let done = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        let folders: Vec<PathBuf> = selected
            .iter()
            .filter(|e| e.is_dir)
            .map(|e| e.path.clone())
            .collect();
        let shared = (bytes.clone(), files.clone(), done.clone(), cancel.clone());
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let (bytes, files, done, cancel) = shared;
            walk(folders, &bytes, &files, &cancel);
            done.store(true, Ordering::Relaxed);
            ctx.request_repaint();
        });
        Self {
            key,
            bytes,
            files,
            done,
            cancel,
        }
    }
}

#[derive(Default)]
pub struct Preview {
    /// 配色與底色設定，由 `App` 保存。
    pub colors: String,
    prefs: Prefs,
    key: Option<(PathBuf, Option<SystemTime>)>,
    loading: Option<Receiver<Loaded>>,
    content: Content,
    /// （設定值, 系統是否深色, 顏色）。
    palette: Option<(String, bool, Palette)>,
    sizing: Option<Sizing>,
}

fn is_image(extension: &str) -> bool {
    matches!(
        extension,
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "heic" | "tif" | "tiff" | "ico" | "avif"
    )
}

/// 使用者會預期看到內容的類型，只剩圖示時要說明。壓縮檔、執行檔等本來就只有圖示；
/// Office 文件要看系統裝了什麼，圖示也可能是正常結果，都不說明。
fn expects_picture(extension: &str) -> bool {
    is_image(extension) || matches!(extension, "pdf" | "mp4" | "m4v" | "mov")
}

/// 判斷是否為文字並解碼；二進位內容回傳 `None`。
fn decode_text(bytes: &[u8]) -> Option<String> {
    let utf16 = |bytes: &[u8], read: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|&p| read(p)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => return Some(utf16(rest, u16::from_le_bytes)),
        [0xFE, 0xFF, rest @ ..] => return Some(utf16(rest, u16::from_be_bytes)),
        _ => {}
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let control = bytes
        .iter()
        .filter(|&&b| b < 32 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0C | 0x1B))
        .count();
    if bytes.contains(&0) || control * 100 > bytes.len() {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text.to_owned()),
        // 只差在最後一個字被截斷
        Err(e) if e.error_len().is_none() => {
            Some(String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned())
        }
        Err(_) => platform::decode_ansi(bytes),
    }
}

fn load(path: &Path, is_dir: bool, extension: &str) -> Loaded {
    const ICON: usize = 320;
    if is_dir {
        return Loaded::Image(platform::thumbnail(path, ICON), None);
    }
    // 雲端檔案讀取內容會觸發下載，要最先判斷
    let reason = if platform::is_online_only(path) {
        Some(Reason::OnlineOnly)
    } else if path.metadata().is_ok_and(|m| m.is_file() && m.len() == 0) {
        Some(Reason::Empty)
    } else {
        None
    };
    if reason.is_some() {
        return Loaded::Image(platform::large_icon(path, ICON), reason);
    }
    let image = is_image(extension);
    // PDF 開頭看起來像文字
    if !image && extension != "pdf" {
        let mut bytes = Vec::new();
        let read =
            std::fs::File::open(path).and_then(|f| f.take(TEXT_LIMIT + 1).read_to_end(&mut bytes));
        if read.is_ok() {
            let truncated = bytes.len() as u64 > TEXT_LIMIT;
            bytes.truncate(TEXT_LIMIT as usize);
            if let Some(text) = decode_text(&bytes) {
                return Loaded::Text { text, truncated };
            }
        }
    }
    if !expects_picture(extension) {
        return Loaded::Image(platform::thumbnail(path, ICON), None);
    }
    match platform::content_thumbnail(path, if image { 1024 } else { ICON }) {
        None => Loaded::Image(platform::large_icon(path, ICON), Some(Reason::Failed)),
        found => Loaded::Image(found, None),
    }
}

/// 透明圖片用的棋盤格。
fn checkerboard(ui: &Ui, area: Rect) {
    const CELL: f32 = 10.0;
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    painter.rect_filled(area, 0.0, Color32::from_gray(245));
    let columns = (area.width() / CELL).ceil() as usize;
    let rows = (area.height() / CELL).ceil() as usize;
    for row in 0..rows {
        for column in (row % 2..columns).step_by(2) {
            let corner = area.min + vec2(column as f32 * CELL, row as f32 * CELL);
            painter.rect_filled(
                Rect::from_min_size(corner, vec2(CELL, CELL)),
                0.0,
                Color32::from_gray(210),
            );
        }
    }
}

impl Preview {
    pub fn new(colors: String, prefs: Prefs) -> Self {
        Self {
            colors,
            prefs,
            ..Default::default()
        }
    }

    fn update(&mut self, ctx: &egui::Context, entry: &Entry) {
        let key = (entry.path.clone(), entry.modified);
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            self.content = Content::Loading;
            // 配色設定和自訂語言檔可能改過，重讀
            self.palette = None;
            feditor::load_languages();
            let (tx, rx) = channel();
            let (path, is_dir, extension) =
                (entry.path.clone(), entry.is_dir, fs::extension(entry));
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(load(&path, is_dir, &extension));
                ctx.request_repaint();
            });
            self.loading = Some(rx);
        }
        if let Some(rx) = &self.loading
            && let Ok(loaded) = rx.try_recv()
        {
            self.loading = None;
            self.content = match loaded {
                Loaded::Image(pixels, reason) => {
                    Content::Image(pixels.map(|p| thumbs::upload(ctx, p)), reason)
                }
                Loaded::Text { text, truncated } => Content::Text {
                    text,
                    truncated,
                    job: None,
                },
            };
        }
    }

    /// 回傳 `true` 表示按了關閉。
    pub fn show(&mut self, ui: &mut Ui, tab: Option<&Tab>) -> bool {
        let mut close = false;
        ui.horizontal(|ui| {
            ui.weak(t("預覽"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = icon_button(
                    ui,
                    Icon::Close,
                    true,
                    &tip(t("關閉預覽窗格"), Shortcut::Preview),
                );
                self.background_menu(ui);
            });
        });
        let Some(tab) = tab else {
            return close;
        };
        let selected: Vec<&Entry> = tab
            .entries
            .iter()
            .filter(|e| tab.selected.contains(&e.path))
            .collect();
        match selected.as_slice() {
            [] => {
                self.sizing = None;
                ui.strong(tab.title());
                ui.weak(t("選取項目即可預覽"));
            }
            [entry] => self.single(ui, entry),
            many => {
                ui.strong(fill(
                    "已選取 {count} 個項目",
                    &[("count", many.len().to_string())],
                ));
                self.total_size(ui, many);
            }
        }
        close
    }

    /// 設定改變後重新上色。
    pub fn set_prefs(&mut self, prefs: Prefs) {
        self.prefs = prefs;
        self.palette = None;
        if let Content::Text { job, .. } = &mut self.content {
            *job = None;
        }
    }

    fn background_menu(&mut self, ui: &mut Ui) {
        ui.menu_button(t("底色"), |ui| {
            let before = self.colors.clone();
            let mut choice = |ui: &mut Ui, id: &str, label: &str| {
                if ui.selectable_label(before == id, label).clicked() {
                    self.colors = id.to_owned();
                    ui.close();
                }
            };
            choice(ui, "", t("跟隨配色"));
            for (id, label, _) in BACKGROUNDS {
                choice(ui, id, t(label));
            }
        });
    }
    fn total_size(&mut self, ui: &mut Ui, selected: &[&Entry]) {
        let current = self.sizing.as_ref().is_some_and(|s| {
            s.key.len() == selected.len() && s.key.iter().zip(selected).all(|(k, e)| *k == e.path)
        });
        if !current {
            self.sizing = Some(Sizing::start(ui.ctx(), selected));
        }
        let Some(sizing) = &self.sizing else {
            return;
        };
        let done = sizing.done.load(Ordering::Relaxed);
        let size = format_size(sizing.bytes.load(Ordering::Relaxed));
        let files = sizing.files.load(Ordering::Relaxed);
        let note = if done { "" } else { t("　計算中…") };
        ui.weak(format!("{}　{size}{note}", t("大小合計")));
        ui.weak(format!("{}　{files}", t("檔案數量")));
        if !done {
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }
    }

    fn single(&mut self, ui: &mut Ui, entry: &Entry) {
        self.update(ui.ctx(), entry);
        ui.add(egui::Label::new(egui::RichText::new(&entry.name).strong()).wrap());
        let mut info = kind(entry);
        if !entry.is_dir {
            info += &format!("　{}", format_size(entry.size));
        }
        ui.weak(info);
        ui.weak(format!(
            "{}　{}",
            t("修改日期"),
            format_time(entry.modified)
        ));
        if entry.is_dir {
            self.total_size(ui, &[entry]);
        } else {
            self.sizing = None;
        }
        ui.add_space(6.0);

        let dark = ui.visuals().dark_mode;
        if !self
            .palette
            .as_ref()
            .is_some_and(|(c, d, _)| *c == self.colors && *d == dark)
        {
            let palette = palette(&self.colors, dark, &self.prefs);
            self.palette = Some((self.colors.clone(), dark, palette));
            if let Content::Text { job, .. } = &mut self.content {
                *job = None;
            }
        }
        let Some((_, _, palette)) = &self.palette else {
            return;
        };
        let area = ui.available_rect_before_wrap();
        if palette.checker {
            checkerboard(ui, area);
        } else if let Some(background) = palette.background {
            ui.painter().rect_filled(area, 4.0, background);
        }
        ui.scope(|ui| {
            // 底色與系統主題明暗不同時，文字顏色跟著底色走
            if palette.dark != dark {
                *ui.visuals_mut() = if palette.dark {
                    egui::Visuals::dark()
                } else {
                    egui::Visuals::light()
                };
            }
            match &mut self.content {
                Content::Loading => {
                    ui.spinner();
                }
                Content::Image(Some(texture), reason) => {
                    // 縮到窗格內，小圖不放大
                    let size = texture.resolution_vec2() / ui.ctx().pixels_per_point();
                    let mut room = ui.available_size();
                    if reason.is_some() {
                        // 留給下方的說明
                        room.y -= 48.0;
                    }
                    let room = room.max(vec2(1.0, 1.0));
                    let scale = (room.x / size.x).min(room.y / size.y).min(1.0);
                    let size = size * scale;
                    let top = ui.cursor().min.y + 4.0;
                    let place =
                        Rect::from_min_size(pos2(area.center().x - size.x / 2.0, top), size);
                    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    ui.painter().image(texture.id(), place, uv, Color32::WHITE);
                    if let Some(reason) = reason {
                        ui.add_space(size.y + 12.0);
                        ui.vertical_centered(|ui| ui.weak(reason.text()));
                    }
                }
                Content::Image(None, reason) => {
                    ui.weak(reason.map_or_else(|| t("沒有可用的預覽"), Reason::text));
                }
                Content::Text {
                    text,
                    truncated,
                    job,
                } => {
                    if *truncated {
                        ui.weak(t("（只顯示前 64 KB）"));
                    }
                    let job =
                        job.get_or_insert_with(|| highlight(text, &entry.name, &palette.syntax));
                    egui::ScrollArea::vertical()
                        .id_salt("preview-text")
                        .auto_shrink(false)
                        .show(ui, |ui| {
                            let mut job = job.clone();
                            job.wrap.max_width = ui.available_width();
                            ui.add(egui::Label::new(job));
                        });
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_text() {
        assert_eq!(decode_text("中文\r\n".as_bytes()).unwrap(), "中文\r\n");
        assert_eq!(decode_text(b"\xEF\xBB\xBFabc").unwrap(), "abc");
        assert_eq!(decode_text(b"\xFF\xFEa\0").unwrap(), "a");
        assert_eq!(decode_text(&"中".as_bytes()[..2]).unwrap(), "");
        assert!(decode_text(b"MZ\x90\0\x03\0").is_none());
    }

    #[test]
    fn explains_why_only_an_icon_is_shown() {
        let dir = std::env::temp_dir().join(format!("mfm-reason-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let reason = |name: &str, content: &[u8]| {
            let path = dir.join(name);
            std::fs::write(&path, content).unwrap();
            let extension = name.rsplit_once('.').map_or("", |(_, e)| e);
            match load(&path, false, extension) {
                Loaded::Image(_, reason) => reason,
                Loaded::Text { .. } => panic!("{name} 不該是文字"),
            }
        };
        for name in ["a.pdf", "a.png", "a.txt", "a.zip", "a"] {
            assert_eq!(reason(name, b""), Some(Reason::Empty), "{name}");
        }
        assert_eq!(reason("b.png", b"\0\x01broken"), Some(Reason::Failed));
        assert_eq!(reason("ok.png", include_bytes!("../assets/icon.png")), None);
        // 本來就只有圖示的類型不必說明
        assert_eq!(reason("b.zip", b"PK\x03\x04\0\0"), None);
        assert!(matches!(load(&dir, true, ""), Loaded::Image(_, None)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn highlighted_text_is_unchanged() {
        let text = "// 中文註解\r\nfn main() { \"字串\" }\n";
        let colors = [Color32::WHITE; 7];
        assert_eq!(
            highlight(text, "a.rs", &colors).text,
            text.replace('\r', "")
        );
        assert_eq!(highlight("甲乙", "a.unknown", &colors).text, "甲乙");
    }

    #[test]
    fn sums_folder_sizes() {
        let dir = std::env::temp_dir().join(format!("mfm-size-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/x"), [0; 10]).unwrap();
        std::fs::write(dir.join("a/b/y"), [0; 5]).unwrap();
        let (bytes, files) = (AtomicU64::new(0), AtomicU64::new(0));
        walk(vec![dir.clone()], &bytes, &files, &AtomicBool::new(false));
        assert_eq!(bytes.into_inner(), 15);
        assert_eq!(files.into_inner(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
