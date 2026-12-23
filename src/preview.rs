//! 預覽窗格：圖片、文字內容，其他類型用系統縮圖，下方列出檔案資訊。

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use eframe::egui::{self, TextureHandle, Ui, vec2};

use crate::fs::{self, Entry};
use crate::platform;
use crate::tab::Tab;
use crate::theme::{Icon, icon_button};
use crate::thumbs;
use crate::views::details::{format_size, format_time, kind};

/// 文字預覽最多讀取的位元組數。
const TEXT_LIMIT: u64 = 64 * 1024;

enum Loaded {
    Image(Option<platform::Pixels>),
    Text { text: String, truncated: bool },
}

#[derive(Default)]
enum Content {
    #[default]
    Loading,
    Image(Option<TextureHandle>),
    Text {
        text: String,
        truncated: bool,
    },
}

#[derive(Default)]
pub struct Preview {
    key: Option<(PathBuf, Option<SystemTime>)>,
    loading: Option<Receiver<Loaded>>,
    content: Content,
}

fn is_image(extension: &str) -> bool {
    matches!(
        extension,
        "jpg" | "jpeg" | "png" | "gif" | "bmp" | "webp" | "heic" | "tif" | "tiff" | "ico" | "avif"
    )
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
    let image = is_image(extension);
    // PDF 開頭看起來像文字；雲端檔案讀取內容會觸發下載
    if !is_dir && !image && extension != "pdf" && !platform::is_online_only(path) {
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
    Loaded::Image(platform::thumbnail(path, if image { 1024 } else { 320 }))
}

impl Preview {
    fn update(&mut self, ctx: &egui::Context, entry: &Entry) {
        let key = (entry.path.clone(), entry.modified);
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            self.content = Content::Loading;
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
                Loaded::Image(pixels) => Content::Image(pixels.map(|p| thumbs::upload(ctx, p))),
                Loaded::Text { text, truncated } => Content::Text { text, truncated },
            };
        }
    }

    /// 回傳 `true` 表示按了關閉。
    pub fn show(&mut self, ui: &mut Ui, tab: Option<&Tab>) -> bool {
        let mut close = false;
        ui.horizontal(|ui| {
            ui.weak("預覽");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = icon_button(ui, Icon::Close, true, "關閉預覽窗格 (Alt+P)");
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
                ui.strong(tab.title());
                ui.weak("選取項目即可預覽");
            }
            [entry] => self.single(ui, entry),
            many => {
                ui.strong(format!("已選取 {} 個項目", many.len()));
                let size: u64 = many.iter().filter(|e| !e.is_dir).map(|e| e.size).sum();
                ui.weak(format!("檔案大小合計 {}", format_size(size)));
            }
        }
        close
    }

    fn single(&mut self, ui: &mut Ui, entry: &Entry) {
        self.update(ui.ctx(), entry);
        ui.add(egui::Label::new(egui::RichText::new(&entry.name).strong()).wrap());
        let mut info = kind(entry);
        if !entry.is_dir {
            info += &format!("　{}", format_size(entry.size));
        }
        ui.weak(info);
        ui.weak(format!("修改日期　{}", format_time(entry.modified)));
        ui.add_space(6.0);
        match &self.content {
            Content::Loading => {
                ui.spinner();
            }
            Content::Image(Some(texture)) => {
                // 縮到窗格內，小圖不放大
                let size = texture.resolution_vec2() / ui.ctx().pixels_per_point();
                let room = ui.available_size().max(vec2(1.0, 1.0));
                let scale = (room.x / size.x).min(room.y / size.y).min(1.0);
                ui.vertical_centered(|ui| {
                    ui.add(egui::Image::new((texture.id(), size * scale)));
                });
            }
            Content::Image(None) => {
                ui.weak("沒有可用的預覽");
            }
            Content::Text { text, truncated } => {
                if *truncated {
                    ui.weak("（只顯示前 64 KB）");
                }
                egui::ScrollArea::vertical()
                    .id_salt("preview-text")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(egui::RichText::new(text).monospace()).wrap());
                    });
            }
        }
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
}
