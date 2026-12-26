//! 剪貼簿與拖放的資料格式，和「檔案」（Nautilus）、Dolphin 等檔案管理員互通。
//!
//! Linux 有 Wayland 與 X11 兩種視窗系統，剪貼簿的做法完全不同，各由一條背景執行緒處理。
//! 這裡是兩者共用的部分：格式轉換，以及剪貼簿目前內容的快照。

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use eframe::egui;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};

use super::plugin::Bridge;
use super::xdg::{file_uri, uri_path};
use crate::dnd::Keys;

/// GNOME 系列的檔案管理員：第一行是 `copy` 或 `cut`，接著每行一個網址。
const GNOME: &str = "x-special/gnome-copied-files";
/// 各程式通用的檔案清單，分不出複製或剪下。
pub(super) const URIS: &str = "text/uri-list";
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

    /// 開始把檔案拖出去；滑鼠左鍵還按著時才有作用。
    fn drag(&self, paths: Vec<PathBuf>);

    /// 滑鼠在視窗裡的位置與按著的按鍵；只有拖進來的檔案由 winit 接收時（X11）才需要。
    fn pointer(&self) -> Option<(egui::Pos2, Keys)> {
        None
    }

    /// 視窗系統的連線即將關閉。
    fn stop(&self) {}
}

/// 其他程式放在剪貼簿裡的內容。兩個函式都可能要等對方回應。
pub(super) trait Source: Send + Sync + 'static {
    fn formats(&self) -> Vec<String>;
    fn read(&self, format: &str) -> Option<Vec<u8>>;
}

/// 剪貼簿裡的文字；其他程式的內容到貼上時才讀取。
#[derive(Clone)]
enum Text {
    None,
    Own(String),
    Remote(Arc<dyn Source>),
}

struct State {
    text: Text,
    files: Option<Files>,
    /// 正在向其他程式讀取。
    reading: bool,
    /// 剪貼簿換過幾次內容；讀完時已經改變就丟掉結果。
    generation: u32,
    sequence: u32,
}

static STATE: Mutex<State> = Mutex::new(State {
    text: Text::None,
    files: None,
    reading: false,
    generation: 0,
    sequence: 0,
});
static CHANGED: Condvar = Condvar::new();
static BACKEND: OnceLock<Box<dyn Backend>> = OnceLock::new();
static CONTEXT: OnceLock<egui::Context> = OnceLock::new();

pub fn init(frame: &(impl HasDisplayHandle + HasWindowHandle), ctx: &egui::Context) {
    let _ = CONTEXT.set(ctx.clone());
    let Ok(window) = frame.window_handle().map(|h| h.as_raw()) else {
        return;
    };
    let backend: Option<Box<dyn Backend>> =
        match (frame.display_handle().map(|h| h.as_raw()), window) {
            (Ok(RawDisplayHandle::Wayland(handle)), RawWindowHandle::Wayland(window)) => {
                super::shadow::start(handle.display, window.surface);
                super::handoff::start_wayland(handle.display, window.surface);
                super::wayland::start(handle.display, window.surface)
                    .map(|clipboard| Box::new(clipboard) as Box<dyn Backend>)
            }
            (_, RawWindowHandle::Xlib(window)) => super::x11::start(window.window as u32)
                .map(|clipboard| Box::new(clipboard) as Box<dyn Backend>),
            (_, RawWindowHandle::Xcb(window)) => super::x11::start(window.window.get())
                .map(|clipboard| Box::new(clipboard) as Box<dyn Backend>),
            _ => None,
        };
    if let Some(backend) = backend {
        let _ = BACKEND.set(backend);
        ctx.add_plugin(Bridge::default());
    }
}

pub(super) fn backend() -> Option<&'static dyn Backend> {
    BACKEND.get().map(|backend| &**backend)
}

pub(super) fn context() -> Option<&'static egui::Context> {
    CONTEXT.get()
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
    pub fn new(paths: &[PathBuf], cut: bool) -> Self {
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

    fn text(text: &str) -> Self {
        Self(TEXT.map(|name| (name, text.as_bytes().to_vec())).into())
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
    let source = source.map(Arc::new);
    current.text = match &source {
        Some(source) => Text::Remote(source.clone()),
        None => Text::None,
    };
    let Some(source) = source else {
        return store(&mut current, None);
    };
    current.reading = true;
    drop(current);
    std::thread::spawn(move || {
        let files = read_files(&*source);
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

pub(super) fn parse_uris(data: &[u8]) -> Vec<PathBuf> {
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
    let pasted = |i: &egui::InputState| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_)));
    CONTEXT.get().is_some_and(|ctx| ctx.input(pasted)) && has_files()
}

fn put(files: Option<Files>, formats: Formats) {
    let mut state = state();
    state.generation = state.generation.wrapping_add(1);
    state.text = match formats.get(TEXT[0]) {
        Some(text) => Text::Own(String::from_utf8_lossy(text).into_owned()),
        None => Text::None,
    };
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

/// 剪貼簿裡的文字；可能要等其他程式回應。
pub(super) fn text() -> Option<String> {
    let text = state().text.clone();
    match text {
        Text::None => None,
        Text::Own(text) => Some(text),
        Text::Remote(source) => {
            let formats = source.formats();
            let name = TEXT
                .iter()
                .find(|name| formats.iter().any(|f| f == *name))?;
            let text = source.read(name)?;
            Some(String::from_utf8_lossy(&text).into_owned())
        }
    }
}

pub(super) fn set_text(text: String) {
    if !text.is_empty() {
        put(None, Formats::text(&text));
    }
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
