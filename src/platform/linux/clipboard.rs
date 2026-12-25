//! 檔案剪貼簿。目前只在 mfm 裡有效，還不能和其他檔案管理員互通。
//!
//! 同時把路徑以文字放進系統剪貼簿：其他程式可以貼上路徑，之後複製了別的東西時，
//! 也能由貼上的文字不同，知道這裡記的檔案已經過期。

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

use eframe::egui;

struct Clipboard {
    files: Option<(Vec<PathBuf>, bool)>,
    text: String,
    sequence: u32,
}

static CLIPBOARD: Mutex<Clipboard> = Mutex::new(Clipboard {
    files: None,
    text: String::new(),
    sequence: 0,
});
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

pub fn init(ctx: &egui::Context) {
    let _ = CONTEXT.set(ctx.clone());
}

fn clipboard() -> MutexGuard<'static, Clipboard> {
    CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner())
}

/// 這一幀是否要貼上檔案。
pub fn take_paste_request() -> bool {
    let Some(ctx) = CONTEXT.get() else {
        return false;
    };
    let pasted = ctx.input(|i| {
        i.events.iter().find_map(|event| match event {
            egui::Event::Paste(text) => Some(text.clone()),
            _ => None,
        })
    });
    pasted.is_some_and(|text| {
        let clipboard = clipboard();
        clipboard.files.is_some() && clipboard.text == text
    })
}

pub fn clipboard_set(paths: &[PathBuf], cut: bool) -> bool {
    let Some(ctx) = CONTEXT.get() else {
        return false;
    };
    let lines: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
    // 貼上時 egui 會把換行統一，這裡先做一樣的處理才能比對
    let text = lines.join("\n").replace("\r\n", "\n");
    ctx.copy_text(text.clone());
    let mut clipboard = clipboard();
    clipboard.files = Some((paths.to_vec(), cut));
    clipboard.text = text;
    clipboard.sequence += 1;
    true
}

pub fn clipboard_get() -> Option<(Vec<PathBuf>, bool)> {
    clipboard().files.clone()
}

/// 「剪下」中的檔案。
pub fn clipboard_cut() -> Vec<PathBuf> {
    match &clipboard().files {
        Some((paths, true)) => paths.clone(),
        _ => Vec::new(),
    }
}

pub fn clipboard_clear() {
    let mut clipboard = clipboard();
    clipboard.files = None;
    clipboard.sequence += 1;
}

pub fn clipboard_sequence() -> u32 {
    clipboard().sequence
}
