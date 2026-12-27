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
use crate::tex;
use crate::theme::{Icon, icon_button, small_icon_button};
use crate::thumbs;
use crate::views::details::{format_size, format_time, kind};

/// 文字預覽最多讀取的位元組數。
const TEXT_LIMIT: u64 = 64 * 1024;
const FONT_SIZE: f32 = 12.5;
/// 超過這個大小的 Markdown 不解析，當一般文字顯示開頭。
const MARKDOWN_LIMIT: u64 = 2 * 1024 * 1024;

/// 超過這個大小的 SVG 不繪製。
const SVG_LIMIT: u64 = 5 * 1024 * 1024;

/// 把 SVG 畫成預乘 alpha 的 RGBA。大圖縮到長邊 1024，小圖示放大到 256 才看得清楚。
/// `zoom` 給定時用原始大小乘上它（匯出用），否則縮放到適合預覽的大小。
fn render_svg(data: &[u8], zoom: Option<f32>) -> Option<platform::Pixels> {
    use resvg::{tiny_skia, usvg};
    static FONTS: std::sync::OnceLock<Arc<usvg::fontdb::Database>> = std::sync::OnceLock::new();
    let fontdb = FONTS
        .get_or_init(|| {
            let mut fonts = usvg::fontdb::Database::new();
            fonts.load_system_fonts();
            Arc::new(fonts)
        })
        .clone();
    let options = usvg::Options {
        fontdb,
        ..Default::default()
    };
    let tree = usvg::Tree::from_data(data, &options).ok()?;
    let size = tree.size();
    let longest = size.width().max(size.height());
    let scale = match zoom {
        Some(zoom) => zoom.min(4096.0 / longest),
        None => longest.clamp(256.0, 1024.0) / longest,
    };
    let width = (size.width() * scale).round().max(1.0) as u32;
    let height = (size.height() * scale).round().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some((width as usize, height as usize, pixmap.take()))
}

/// 目前配色的語法顏色放在 egui 的暫存資料裡，給 Markdown 的程式碼區塊取用。
fn syntax_colors_id() -> egui::Id {
    egui::Id::unique("markdown-syntax-colors")
}

/// 啟動時呼叫一次：讓 Markdown 預覽用 mfm 的配色、字型和雲端檔案規則。
pub fn set_markdown_host() {
    egui_kit_markdown::set_host(egui_kit_markdown::Host {
        syntax_colors: |ctx, dark| {
            ctx.data(|d| d.get_temp(syntax_colors_id()))
                .unwrap_or_else(|| feditor::scheme::default_for(dark).syntax_colors())
        },
        button: |ui, button, tip| {
            let icon = match button {
                egui_kit_markdown::Button::Copy => Icon::Copy,
                egui_kit_markdown::Button::Save => Icon::Save,
            };
            small_icon_button(ui, icon, tip)
        },
        load_font: |_| platform::diagram_font(false),
        default_font_name: || None,
        cjk_font: || {
            static FONT: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
            FONT.get_or_init(|| platform::diagram_font(true)).as_deref()
        },
        can_read: |path| !platform::is_online_only(path),
        open_url: |_, url| {
            if allowed_url(url) {
                platform::open_url(url);
            }
        },
    });
}

/// 單獨存檔的圖表：回傳對應的 Markdown 圍欄語言。
fn diagram_language(extension: &str) -> Option<&'static str> {
    match extension {
        "mmd" | "mermaid" => Some("mermaid"),
        "dot" | "gv" => Some("dot"),
        _ => None,
    }
}

fn is_markdown(extension: &str) -> bool {
    matches!(extension, "md" | "markdown" | "mdown" | "mkd")
}

/// 只放行網頁和信箱，其他協定可能啟動任意程式。
fn allowed_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

/// 單純的底色選項：（代號, 名稱, 顏色），色票面板一列四個。
const BACKGROUNDS: [(&str, &str, Color32); 16] = [
    ("bg:white", "白色", Color32::from_rgb(0xff, 0xff, 0xff)),
    ("bg:black", "黑色", Color32::from_rgb(0x00, 0x00, 0x00)),
    ("bg:gray", "灰色", Color32::from_rgb(0x80, 0x80, 0x80)),
    (
        "bg:light_gray",
        "淺灰色",
        Color32::from_rgb(0xd9, 0xd9, 0xd9),
    ),
    ("bg:cream", "米色", Color32::from_rgb(0xff, 0xf1, 0xd6)),
    ("bg:blue", "淺藍色", Color32::from_rgb(0xdc, 0xee, 0xff)),
    ("bg:green", "淺綠色", Color32::from_rgb(0xe3, 0xf4, 0xdf)),
    ("bg:pink", "淺粉色", Color32::from_rgb(0xff, 0xe4, 0xe8)),
    (
        "bg:dark_gray",
        "深灰色",
        Color32::from_rgb(0x30, 0x34, 0x3b),
    ),
    ("bg:slate", "灰藍色", Color32::from_rgb(0x46, 0x55, 0x68)),
    (
        "bg:dark_blue",
        "深藍色",
        Color32::from_rgb(0x14, 0x24, 0x3b),
    ),
    (
        "bg:dark_green",
        "深綠色",
        Color32::from_rgb(0x18, 0x36, 0x2b),
    ),
    (
        "bg:dark_purple",
        "深紫色",
        Color32::from_rgb(0x30, 0x22, 0x3d),
    ),
    ("bg:dark_red", "深紅色", Color32::from_rgb(0x45, 0x23, 0x2c)),
    (
        "bg:dark_brown",
        "深棕色",
        Color32::from_rgb(0x3d, 0x30, 0x26),
    ),
    (
        "bg:dark_teal",
        "深青色",
        Color32::from_rgb(0x0f, 0x34, 0x40),
    ),
];
/// 看透明圖片用的棋盤格。
const CHECKER: &str = "bg:checker";

/// 深色底要改用淺色文字。
fn is_dark(color: Color32) -> bool {
    let [r, g, b, _] = color.to_array().map(u32::from);
    (r * 299 + g * 587 + b * 114) / 1000 < 140
}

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
    let plain = if choice == CHECKER {
        Some(Color32::from_gray(235))
    } else {
        BACKGROUNDS.iter().find(|b| b.0 == choice).map(|b| b.2)
    };
    match plain {
        Some(color) => {
            let dark = is_dark(color);
            Palette {
                background: Some(color),
                checker: choice == CHECKER,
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
    Text {
        text: String,
        truncated: bool,
    },
    Markdown {
        text: String,
        blocks: Vec<egui_kit_markdown::Block>,
    },
    Svg {
        pixels: platform::Pixels,
        text: String,
    },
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
    Markdown {
        text: String,
        blocks: Vec<egui_kit_markdown::Block>,
        /// 原始碼上色後的結果；換配色時清掉。
        job: Option<LayoutJob>,
        sync: egui_kit_markdown::ScrollSync,
    },
    Svg {
        texture: TextureHandle,
        text: String,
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
    /// Markdown 顯示原始碼而不是排版後的樣子。
    raw_markdown: bool,
    /// 點到的本機連結；只帶過去，不直接執行。
    link: Option<PathBuf>,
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
    let limit = match extension {
        "svg" => SVG_LIMIT,
        "tex" => MARKDOWN_LIMIT,
        e if is_markdown(e) || diagram_language(e).is_some() => MARKDOWN_LIMIT,
        _ => 0,
    };
    // 有排版預覽的類型；讀不出來或不適用時，往下照一般檔案處理
    if !is_dir
        && limit > 0
        && !platform::is_online_only(path)
        && std::fs::metadata(path).is_ok_and(|m| m.len() > 0 && m.len() <= limit)
        && let Ok(bytes) = std::fs::read(path)
        && let Some(text) = decode_text(&bytes)
    {
        if extension == "svg" {
            if let Some(pixels) = render_svg(&bytes, None) {
                return Loaded::Svg { pixels, text };
            }
        } else if extension == "tex" {
            if let Some(formulas) = tex::formulas(&text) {
                let blocks = formulas
                    .into_iter()
                    .map(egui_kit_markdown::Block::Math)
                    .collect();
                return Loaded::Markdown { text, blocks };
            }
        } else if let Some(language) = diagram_language(extension) {
            let blocks = vec![egui_kit_markdown::Block::Code {
                lang: language.to_owned(),
                text: text.clone(),
            }];
            return Loaded::Markdown { text, blocks };
        } else {
            let blocks = egui_kit_markdown::parse_markdown(&text);
            return Loaded::Markdown { text, blocks };
        }
    }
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
        return Loaded::Image(platform::thumbnail(path, platform::DOCUMENT_PREVIEW), None);
    }
    match platform::content_thumbnail(
        path,
        if image {
            1024
        } else {
            platform::DOCUMENT_PREVIEW
        },
    ) {
        None => Loaded::Image(platform::large_icon(path, ICON), Some(Reason::Failed)),
        found => Loaded::Image(found, None),
    }
}

/// 一格色票。`id` 空字串是「跟隨配色」，填 `follow`（配色實際會用的底色）；寬的那兩格在上面寫名稱。
fn swatch(
    ui: &mut Ui,
    id: &str,
    size: egui::Vec2,
    selected: bool,
    follow: Color32,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let visuals = ui.visuals();
    let (weak, text, accent) = (
        visuals.widgets.noninteractive.bg_stroke.color,
        visuals.text_color(),
        visuals.selection.stroke.color,
    );
    let wide = size.x > 60.0;
    let label = if id.is_empty() {
        ui.painter().rect_filled(rect, 4.0, follow);
        let color = if is_dark(follow) {
            Color32::from_gray(235)
        } else {
            Color32::from_gray(30)
        };
        Some((t("跟隨配色"), color))
    } else if id == CHECKER {
        checkerboard(ui, rect);
        Some((t("棋盤格"), Color32::BLACK))
    } else {
        if let Some(&(_, _, color)) = BACKGROUNDS.iter().find(|b| b.0 == id) {
            ui.painter().rect_filled(rect, 4.0, color);
        }
        None
    };
    if let Some((label, color)) = label.filter(|_| wide) {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            FontId::proportional(13.0),
            color,
        );
    }
    let stroke = if selected {
        egui::Stroke::new(2.0, accent)
    } else if response.hovered() {
        egui::Stroke::new(1.5, text)
    } else {
        egui::Stroke::new(1.0, weak)
    };
    ui.painter()
        .rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
    response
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

/// 上色的原始碼，自動換行、可上下捲動。
fn source_view(ui: &mut Ui, job: &LayoutJob) {
    egui::ScrollArea::vertical()
        .id_salt("preview-source")
        .auto_shrink(false)
        .show(ui, |ui| {
            let mut job = job.clone();
            job.wrap.max_width = ui.available_width();
            ui.add(egui::Label::new(job));
        });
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
                Loaded::Svg { pixels, text } => Content::Svg {
                    texture: thumbs::upload(ctx, pixels),
                    text,
                    job: None,
                },
                Loaded::Markdown { text, blocks } => Content::Markdown {
                    text,
                    blocks,
                    job: None,
                    sync: egui_kit_markdown::ScrollSync {
                        set_offset: Some(0.0),
                        ..Default::default()
                    },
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
                if matches!(self.content, Content::Markdown { .. } | Content::Svg { .. }) {
                    ui.toggle_value(&mut self.raw_markdown, t("原始碼"));
                }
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

    /// 取走這一幀點到的連結。
    pub fn take_link(&mut self) -> Option<PathBuf> {
        self.link.take()
    }

    /// 設定改變後重新上色。
    pub fn set_prefs(&mut self, prefs: Prefs) {
        self.prefs = prefs;
        self.palette = None;
        if let Content::Text { job, .. }
        | Content::Markdown { job, .. }
        | Content::Svg { job, .. } = &mut self.content
        {
            *job = None;
        }
    }

    /// 標題列上的小色塊；按下展開色票面板。
    fn background_menu(&mut self, ui: &mut Ui) {
        let dark = ui.visuals().dark_mode;
        let colors = self.prefs.colors();
        // 沒有用配色時沿用窗格底色（見 `palette`）
        let follow = if colors.applies(dark) {
            colors.scheme(dark).get(Role::EditorBg)
        } else {
            ui.visuals().faint_bg_color
        };
        let button =
            swatch(ui, &self.colors, vec2(16.0, 16.0), false, follow).on_hover_text(t("底色"));
        egui::Popup::menu(&button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                const CELL: egui::Vec2 = vec2(36.0, 28.0);
                const GAP: f32 = 6.0;
                let width = 4.0 * CELL.x + 3.0 * GAP;
                ui.spacing_mut().item_spacing = vec2(GAP, GAP);
                ui.set_width(width);
                let mut chosen = None;
                let mut pick = |ui: &mut Ui, id: &'static str, size: egui::Vec2, name: &str| {
                    if swatch(ui, id, size, self.colors == id, follow)
                        .on_hover_text(name)
                        .clicked()
                    {
                        chosen = Some(id);
                    }
                };
                let wide = vec2(width, CELL.y);
                pick(ui, "", wide, t("跟隨配色"));
                for row in BACKGROUNDS.chunks(4) {
                    ui.horizontal(|ui| {
                        for &(id, name, _) in row {
                            pick(ui, id, CELL, t(name));
                        }
                    });
                }
                pick(ui, CHECKER, wide, t("棋盤格（看透明圖片）"));
                if let Some(id) = chosen {
                    self.colors = id.to_owned();
                    ui.close();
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
            if entry.trashed.is_some() {
                t("刪除日期")
            } else {
                t("修改日期")
            },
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
            if let Content::Text { job, .. }
            | Content::Markdown { job, .. }
            | Content::Svg { job, .. } = &mut self.content
            {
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
                Content::Svg { texture, text, job } => {
                    if self.raw_markdown {
                        let job = job
                            .get_or_insert_with(|| highlight(text, &entry.name, &palette.syntax));
                        source_view(ui, job);
                    } else {
                        let size = texture.resolution_vec2() / ui.ctx().pixels_per_point();
                        // 上方留給浮動按鈕
                        let room = (ui.available_size() - vec2(0.0, 32.0)).max(vec2(1.0, 1.0));
                        let size = size * (room.x / size.x).min(room.y / size.y).min(1.0);
                        let top = ui.cursor().min.y + 32.0;
                        let place =
                            Rect::from_min_size(pos2(area.center().x - size.x / 2.0, top), size);
                        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                        ui.painter().image(texture.id(), place, uv, Color32::WHITE);
                        let id = ui.scope_id().with("preview-svg");
                        let response = ui.interact(place, id, egui::Sense::click());
                        egui_kit_markdown::svg_menu(ui, place, &response, text, &|| {
                            let (width, height, pixels) = render_svg(text.as_bytes(), Some(2.0))?;
                            Some(egui::ColorImage::from_rgba_premultiplied(
                                [width, height],
                                &pixels,
                            ))
                        });
                    }
                }
                Content::Markdown {
                    text,
                    blocks,
                    job,
                    sync,
                } => {
                    if self.raw_markdown {
                        let job = job
                            .get_or_insert_with(|| highlight(text, &entry.name, &palette.syntax));
                        source_view(ui, job);
                    } else {
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(syntax_colors_id(), palette.syntax));
                        if let Some(y) = sync.anchor_jump.take() {
                            sync.set_offset = Some(y);
                        }
                        let base = entry.path.parent();
                        egui_kit_markdown::show(ui, blocks, base, 0, sync);
                        if let Some(url) = egui_kit_markdown::take_clicked_link(ui.ctx())
                            && let egui_kit_markdown::LinkTarget::File(path) =
                                egui_kit_markdown::classify_link(&url, base)
                        {
                            self.link = Some(path);
                        }
                    }
                }
                Content::Text {
                    text,
                    truncated,
                    job,
                } => {
                    // 本來該排版的類型退回顯示原始碼時，說明原因
                    let notice = match fs::extension(entry).as_str() {
                        "tex" => Some(t("無法排版預覽：只支援由數學式組成的 .tex，以下顯示原始碼")),
                        "svg" => Some(t("無法排版預覽：這個 SVG 畫不出來，以下顯示原始碼")),
                        _ => None,
                    };
                    if let Some(notice) = notice {
                        ui.add(egui::Label::new(egui::RichText::new(notice).weak()).wrap());
                        ui.add_space(4.0);
                    }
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
                Loaded::Text { .. } | Loaded::Markdown { .. } | Loaded::Svg { .. } => {
                    panic!("{name} 不該是文字")
                }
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
    fn markdown_is_parsed_and_other_text_is_not() {
        let dir = std::env::temp_dir().join(format!("mfm-markdown-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let loaded = |name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, "# 標題\n").unwrap();
            load(&path, false, name.rsplit_once('.').map_or("", |(_, e)| e))
        };
        assert!(matches!(loaded("a.md"), Loaded::Markdown { blocks, .. } if blocks.len() == 1));
        assert!(matches!(loaded("a.txt"), Loaded::Text { .. }));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn svg_and_math_only_tex_are_drawn() {
        let dir = std::env::temp_dir().join(format!("mfm-drawn-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let loaded = |name: &str, content: &str| {
            let path = dir.join(name);
            std::fs::write(&path, content).unwrap();
            load(&path, false, name.rsplit_once('.').map_or("", |(_, e)| e))
        };
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10"/></svg>"#;
        assert!(matches!(
            loaded("a.svg", svg),
            Loaded::Svg {
                pixels: (256, 128, _),
                ..
            }
        ));
        assert!(matches!(loaded("b.svg", "<svg"), Loaded::Text { .. }));
        assert!(
            matches!(loaded("a.tex", "$$x^2$$"), Loaded::Markdown { blocks, .. } if blocks.len() == 1)
        );
        assert!(matches!(
            loaded("b.tex", "\\documentclass{article}"),
            Loaded::Text { .. }
        ));
        for name in ["a.mmd", "a.dot"] {
            assert!(
                matches!(loaded(name, "a -> b"), Loaded::Markdown { .. }),
                "{name}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dark_backgrounds_use_light_text() {
        let dark: Vec<&str> = BACKGROUNDS
            .iter()
            .filter(|b| is_dark(b.2))
            .map(|b| b.0)
            .collect();
        for (id, _, _) in BACKGROUNDS {
            let expected = id == "bg:black"
                || id == "bg:gray"
                || id == "bg:slate"
                || id.starts_with("bg:dark_");
            assert_eq!(dark.contains(&id), expected, "{id}");
        }
    }

    #[test]
    fn only_web_and_mail_links_are_opened() {
        for url in ["http://a", "HTTPS://a/b", " mailto:a@b.c"] {
            assert!(allowed_url(url), "{url}");
        }
        for url in [
            "file:///C:/a.exe",
            "ms-settings:",
            "javascript:alert(1)",
            "vscode://x",
            "a.exe",
        ] {
            assert!(!allowed_url(url), "{url}");
        }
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
