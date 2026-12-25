//! 檔案剪貼簿，和「檔案」（Nautilus）、Dolphin 等檔案管理員互通。
//!
//! Linux 有 Wayland 與 X11 兩種視窗系統，剪貼簿的做法完全不同，各由一條背景執行緒處理。
//! 這裡是兩者共用的部分：格式轉換，以及剪貼簿目前內容的快照。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use eframe::egui;
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

use super::xdg::{file_uri, uri_path};

/// GNOME 系列的檔案管理員：第一行是 `copy` 或 `cut`，接著每行一個網址。
const GNOME: &str = "x-special/gnome-copied-files";
/// 各程式通用的檔案清單，分不出複製或剪下。
const URIS: &str = "text/uri-list";
/// KDE 用另一種格式標示剪下。
const KDE_CUT: &str = "application/x-kde-cutselection";
const TEXT: [&str; 4] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
];

/// 讀取其他程式的剪貼簿最多等這麼久。
pub(super) const TIMEOUT: Duration = Duration::from_secs(2);

/// 檔案與是否為剪下。
type Files = (Vec<PathBuf>, bool);

/// 視窗系統的剪貼簿。
pub(super) trait Backend: Send + Sync {
    /// 放進剪貼簿；沒有任何格式代表清除。
    fn offer(&self, formats: Formats);

    /// 視窗系統的連線即將關閉。
    fn stop(&self) {}
}

/// 其他程式放在剪貼簿裡的內容。兩個函式都可能要等對方回應。
pub(super) trait Source: Send + 'static {
    fn formats(&self) -> Vec<String>;
    fn read(&self, format: &str) -> Option<Vec<u8>>;
}

struct State {
    files: Option<Files>,
    /// 正在向其他程式讀取。
    reading: bool,
    /// 剪貼簿換過幾次內容；讀完時已經改變就丟掉結果。
    generation: u32,
    sequence: u32,
}

static STATE: Mutex<State> = Mutex::new(State {
    files: None,
    reading: false,
    generation: 0,
    sequence: 0,
});
static CHANGED: Condvar = Condvar::new();
static BACKEND: OnceLock<Box<dyn Backend>> = OnceLock::new();
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

pub fn init(frame: &impl HasDisplayHandle, ctx: &egui::Context) {
    let _ = CONTEXT.set(ctx.clone());
    let backend: Option<Box<dyn Backend>> = match frame.display_handle().map(|h| h.as_raw()) {
        Ok(RawDisplayHandle::Wayland(handle)) => super::wayland::start(handle.display)
            .map(|clipboard| Box::new(clipboard) as Box<dyn Backend>),
        Ok(RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_)) => {
            super::x11::start().map(|clipboard| Box::new(clipboard) as Box<dyn Backend>)
        }
        _ => None,
    };
    if let Some(backend) = backend {
        let _ = BACKEND.set(backend);
    }
}

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn store(state: &mut State, files: Option<Files>) {
    state.reading = false;
    if state.files != files {
        state.files = files;
        state.sequence = state.sequence.wrapping_add(1);
        if let Some(ctx) = CONTEXT.get() {
            ctx.request_repaint();
        }
    }
    CHANGED.notify_all();
}

/// 要放進剪貼簿的內容，依格式名稱取得。
#[derive(Clone, Default)]
pub(super) struct Formats(Vec<(&'static str, Vec<u8>)>);

impl Formats {
    fn new(paths: &[PathBuf], cut: bool) -> Self {
        if paths.is_empty() {
            return Self::default();
        }
        let uris: Vec<String> = paths.iter().map(|p| file_uri(p)).collect();
        let action = if cut { "cut" } else { "copy" };
        let text: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
        let mut formats = vec![
            (GNOME, format!("{action}\n{}", uris.join("\n"))),
            (URIS, format!("{}\r\n", uris.join("\r\n"))),
        ];
        if cut {
            formats.push((KDE_CUT, "1".into()));
        }
        // 貼到文字編輯器時是路徑
        formats.extend(TEXT.map(|name| (name, text.join("\n"))));
        let formats = formats.into_iter().map(|(n, data)| (n, data.into_bytes()));
        Self(formats.collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn names(&self) -> impl Iterator<Item = &'static str> {
        self.0.iter().map(|(name, _)| *name)
    }

    pub fn get(&self, name: &str) -> Option<&[u8]> {
        let (_, data) = self.0.iter().find(|(n, _)| *n == name)?;
        Some(data)
    }
}

/// 其他程式換了剪貼簿的內容；`None` 代表清空。
pub(super) fn selection_changed(source: Option<impl Source>) {
    let mut current = state();
    current.generation = current.generation.wrapping_add(1);
    let generation = current.generation;
    let Some(source) = source else {
        return store(&mut current, None);
    };
    current.reading = true;
    drop(current);
    std::thread::spawn(move || {
        let files = read_files(&source);
        let mut state = state();
        if state.generation == generation {
            store(&mut state, files);
        }
    });
}

fn read_files(source: &impl Source) -> Option<Files> {
    let formats = source.formats();
    let read = |name: &str| {
        let offered = formats.iter().any(|f| f == name);
        offered.then(|| source.read(name)).flatten()
    };
    if let Some(files) = read(GNOME).and_then(|data| parse_gnome(&data)) {
        return Some(files);
    }
    let paths = parse_uris(&read(URIS)?);
    let cut = read(KDE_CUT).is_some_and(|data| data.starts_with(b"1"));
    (!paths.is_empty()).then_some((paths, cut))
}

fn parse_uris(data: &[u8]) -> Vec<PathBuf> {
    let text = String::from_utf8_lossy(data);
    // `#` 開頭是註解；有些程式會在結尾多一個 NUL
    text.trim_end_matches('\0')
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(uri_path)
        .collect()
}

fn parse_gnome(data: &[u8]) -> Option<Files> {
    let split = data.iter().position(|b| *b == b'\n')?;
    let cut = match &data[..split] {
        b"cut" => true,
        b"copy" => false,
        _ => return None,
    };
    let paths = parse_uris(&data[split..]);
    (!paths.is_empty()).then_some((paths, cut))
}

/// 這一幀是否要貼上檔案。
pub fn take_paste_request() -> bool {
    /// 這次按下 V 時已經收到貼上事件。
    static PASTED: AtomicBool = AtomicBool::new(false);
    let Some(ctx) = CONTEXT.get() else {
        return false;
    };
    let requested = ctx.input(|i| {
        let mut requested = false;
        for event in &i.events {
            match event {
                egui::Event::Paste(_) => {
                    requested = true;
                    PASTED.store(true, Ordering::Relaxed);
                }
                // 剪貼簿沒有附上文字時，egui 不會送出貼上事件，只看得到放開按鍵
                egui::Event::Key {
                    key: egui::Key::V,
                    pressed: false,
                    modifiers,
                    ..
                } => {
                    let pasted = PASTED.swap(false, Ordering::Relaxed);
                    requested |= !pasted && modifiers.command_only();
                }
                _ => {}
            }
        }
        requested
    });
    requested && has_files()
}

fn put(files: Option<Files>, formats: Formats) {
    let mut state = state();
    state.generation = state.generation.wrapping_add(1);
    store(&mut state, files);
    drop(state);
    if let Some(backend) = BACKEND.get() {
        backend.offer(formats);
    }
}

pub fn clipboard_set(paths: &[PathBuf], cut: bool) -> bool {
    put(Some((paths.to_vec(), cut)), Formats::new(paths, cut));
    true
}

pub fn clipboard_clear() {
    put(None, Formats::default());
}

/// 視窗系統的連線關閉之前呼叫。
pub fn stop() {
    if let Some(backend) = BACKEND.get() {
        backend.stop();
    }
}

/// 等背景讀取結束，才不會貼到上一次的內容。
fn settled() -> MutexGuard<'static, State> {
    let result = CHANGED.wait_timeout_while(state(), TIMEOUT, |state| state.reading);
    result.unwrap_or_else(|e| e.into_inner()).0
}

pub fn has_files() -> bool {
    settled().files.is_some()
}

pub fn clipboard_get() -> Option<(Vec<PathBuf>, bool)> {
    settled().files.clone()
}

/// 「剪下」中的檔案。
pub fn clipboard_cut() -> Vec<PathBuf> {
    match &state().files {
        Some((paths, true)) => paths.clone(),
        _ => Vec::new(),
    }
}

/// 剪貼簿裡的檔案每次變動都會改變。
pub fn clipboard_sequence() -> u32 {
    state().sequence
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_round_trip() {
        let paths = vec![PathBuf::from("/a/中 文.txt"), PathBuf::from("/b#c")];
        for cut in [false, true] {
            let formats = Formats::new(&paths, cut);
            let gnome = parse_gnome(formats.get(GNOME).unwrap()).unwrap();
            assert_eq!(gnome, (paths.clone(), cut));
            assert_eq!(parse_uris(formats.get(URIS).unwrap()), paths);
            assert_eq!(formats.get(KDE_CUT).is_some(), cut);
            assert_eq!(
                formats.get("text/plain").unwrap(),
                "/a/中 文.txt\n/b#c".as_bytes()
            );
        }
        assert!(Formats::new(&[], false).is_empty());
    }

    #[test]
    fn ignores_what_is_not_a_file() {
        assert_eq!(parse_gnome(b"copy\nsftp://host/a"), None);
        assert_eq!(parse_gnome(b"something else"), None);
        let text = b"# comment\r\nhttps://example.com\r\nfile:///x\r\n\0";
        assert_eq!(parse_uris(text), [PathBuf::from("/x")]);
    }
}
