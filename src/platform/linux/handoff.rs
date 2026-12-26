//! 把要開啟的資料夾交給已經開著的 mfm 視窗，而不是每次都開新視窗。
//!
//! 每個 mfm 在 `$XDG_RUNTIME_DIR/mfm` 放一個以行程編號命名的 socket；取得焦點時更新它的時間，
//! 新啟動的 mfm 由新到舊逐一嘗試，就會找到最近使用的視窗。

use std::ffi::{CString, OsString, c_void};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui;
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_surface};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, delegate_noop};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1;

/// 等待另一個正在啟動的 mfm 多久。
const STARTING: Duration = Duration::from_secs(10);

/// 等待視窗回應多久。
const ANSWER: Duration = Duration::from_secs(5);

/// 一次傳送的內容上限；路徑不會更長。
const LIMIT: u64 = 64 * 1024;

static FOLDERS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// 啟動期間鎖住的檔案：同時開好幾個資料夾時，後面的等第一個視窗出現再交給它。
static STARTUP: Mutex<Option<File>> = Mutex::new(None);
/// 自己的 socket。
static SOCKET: Mutex<Option<PathBuf>> = Mutex::new(None);
static ACTIVATION: Mutex<Option<Activation>> = Mutex::new(None);
/// 啟動 mfm 的程式給的憑證，有了它才能跳到最前面。
static TOKEN: Mutex<Option<String>> = Mutex::new(None);

fn folder() -> Option<PathBuf> {
    // 只有使用者自己能存取的位置
    let folder = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("mfm");
    fs::create_dir_all(&folder).ok()?;
    Some(folder)
}

/// 交給最近使用的 mfm 視窗並帶到最前面；`path` 為 `None` 時只帶到最前面。
/// 回傳 `false` 表示沒有視窗接手，要自己開。
pub fn hand_off(path: Option<&Path>) -> bool {
    let Some(folder) = folder() else {
        return false;
    };
    let lock = lock(&folder.join("startup.lock"));
    let token = TOKEN.lock().ok().and_then(|token| token.clone());
    if deliver(&folder, path, &token.unwrap_or_default()) {
        return true;
    }
    if let Ok(mut startup) = STARTUP.lock() {
        *startup = lock;
    }
    false
}

/// 等到沒有其他 mfm 正在啟動；等太久就不等了。
fn lock(path: &Path) -> Option<File> {
    let file = File::create(path).ok()?;
    let deadline = Instant::now() + STARTING;
    // SAFETY: 檔案在呼叫期間都開著
    while unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        if Instant::now() > deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Some(file)
}

fn deliver(folder: &Path, path: Option<&Path>, token: &str) -> bool {
    let mut sockets: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "socket"))
        .filter_map(|path| Some((path.metadata().ok()?.modified().ok()?, path)))
        .collect();
    sockets.sort();
    sockets.iter().rev().any(|(_, socket)| {
        let mut stream = match UnixStream::connect(socket) {
            Ok(stream) => stream,
            Err(error) => {
                // 沒有正常結束的 mfm 留下來的
                if error.kind() == std::io::ErrorKind::ConnectionRefused {
                    let _ = fs::remove_file(socket);
                }
                return false;
            }
        };
        let mut message = token.as_bytes().to_vec();
        message.push(0);
        message.extend(path.map_or(&[][..], |p| p.as_os_str().as_bytes()));
        let mut answer = [0];
        stream.set_read_timeout(Some(ANSWER)).is_ok()
            && stream.write_all(&message).is_ok()
            && stream.shutdown(std::net::Shutdown::Write).is_ok()
            && stream.read_exact(&mut answer).is_ok()
    })
}

/// 收下一個要求；回傳憑證與資料夾。
fn receive(stream: &mut UnixStream) -> Option<(String, Option<PathBuf>)> {
    stream.set_read_timeout(Some(ANSWER)).ok()?;
    let mut message = Vec::new();
    stream.take(LIMIT).read_to_end(&mut message).ok()?;
    let split = message.iter().position(|b| *b == 0)?;
    let path = message.split_off(split + 1);
    message.pop();
    let path = (!path.is_empty()).then(|| OsString::from_vec(path).into());
    Some((String::from_utf8(message).ok()?, path))
}

/// 主視窗建立後呼叫：從現在起可以接收資料夾。
pub(super) fn init(ctx: &egui::Context) {
    // 沒交出去、自己開視窗時，憑證用來結束系統的「正在啟動」狀態
    let token = TOKEN.lock().ok().and_then(|mut token| token.take());
    if let Some(token) = token {
        activate(&token);
    }
    if let Some(folder) = folder() {
        let socket = folder.join(format!("{}.socket", std::process::id()));
        let _ = fs::remove_file(&socket);
        if let Ok(listener) = UnixListener::bind(&socket) {
            if let Ok(mut own) = SOCKET.lock() {
                *own = Some(socket);
            }
            let ctx = ctx.clone();
            std::thread::spawn(move || listen(&listener, &ctx));
        }
    }
    if let Ok(mut startup) = STARTUP.lock() {
        *startup = None;
    }
}

fn listen(listener: &UnixListener, ctx: &egui::Context) {
    for mut stream in listener.incoming().flatten() {
        let Some((token, path)) = receive(&mut stream) else {
            continue;
        };
        if let Some(path) = path
            && let Ok(mut folders) = FOLDERS.lock()
        {
            folders.push(path);
        }
        // 視窗被蓋住時 Wayland 不讓它重畫，所以不能等到下一幀才帶到前面
        if !activate(&token) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        ctx.request_repaint();
        let _ = stream.write_all(&[1]);
    }
}

/// 上次呼叫之後收到的資料夾；每一幀呼叫。
pub fn take_folders(ctx: &egui::Context) -> Vec<PathBuf> {
    let focused = |e: &egui::Event| matches!(e, egui::Event::WindowFocused(true));
    if ctx.input(|i| i.events.iter().any(focused)) {
        touch();
    }
    FOLDERS
        .lock()
        .map(|mut folders| std::mem::take(&mut *folders))
        .unwrap_or_default()
}

/// 更新 socket 的時間，表示這個視窗最近用過。
fn touch() {
    let socket = SOCKET.lock().ok().and_then(|socket| socket.clone());
    if let Some(path) = socket.and_then(|s| CString::new(s.into_os_string().into_vec()).ok()) {
        // SAFETY: 路徑是有效的字串；空指標代表現在的時間
        unsafe { libc::utimensat(libc::AT_FDCWD, path.as_ptr(), std::ptr::null(), 0) };
    }
}

/// 視窗關閉之前呼叫。
pub(super) fn stop() {
    if let Some(socket) = SOCKET.lock().ok().and_then(|mut socket| socket.take()) {
        let _ = fs::remove_file(socket);
    }
    if let Ok(mut activation) = ACTIVATION.lock() {
        *activation = None;
    }
}

/// 啟動時呼叫一次：取出憑證，之後由 mfm 開啟的程式才不會拿去用。
pub fn take_token() {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").ok();
    if let Ok(mut stored) = TOKEN.lock() {
        *stored = token.filter(|token| !token.is_empty());
    }
    for name in ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"] {
        // SAFETY: 在任何其他執行緒啟動之前、於 main 開頭呼叫
        unsafe { std::env::remove_var(name) };
    }
}

/// Wayland 上把視窗帶到最前面需要的物件；X11 由 winit 處理。
struct Activation {
    connection: Connection,
    manager: xdg_activation_v1::XdgActivationV1,
    window: wl_surface::WlSurface,
}

struct Events;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Events {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Events: xdg_activation_v1::XdgActivationV1);

/// `display` 與 `window` 是 winit 的連線與主視窗，在 [`stop`] 之前必須有效。
pub(super) fn start_wayland(display: NonNull<c_void>, window: NonNull<c_void>) {
    let create = || {
        // SAFETY: 視窗與連線關閉之前會呼叫 `stop`
        let connection = Connection::from_backend(unsafe {
            Backend::from_foreign_display(display.as_ptr().cast())
        });
        // SAFETY: 主視窗的表面屬於同一條連線，在 `stop` 之前都有效
        let id = unsafe {
            ObjectId::from_ptr(wl_surface::WlSurface::interface(), window.as_ptr().cast())
        };
        let window = wl_surface::WlSurface::from_id(&connection, id.ok()?).ok()?;
        let (globals, queue) = registry_queue_init::<Events>(&connection).ok()?;
        let manager = globals.bind(&queue.handle(), 1..=1, ()).ok()?;
        Some(Activation {
            connection,
            manager,
            window,
        })
    };
    if let Ok(mut activation) = ACTIVATION.lock() {
        *activation = create();
    }
}

/// 回傳 `false` 表示不是 Wayland，或沒有憑證。
fn activate(token: &str) -> bool {
    let Ok(activation) = ACTIVATION.lock() else {
        return false;
    };
    match &*activation {
        Some(a) if !token.is_empty() => {
            a.manager.activate(token.to_owned(), &a.window);
            a.connection.flush().is_ok()
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delivers_to_the_latest_window() {
        let dir = std::env::temp_dir().join(format!("mfm-handoff-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // 已經結束的 mfm 留下的 socket
        drop(UnixListener::bind(dir.join("1.socket")).unwrap());
        assert!(!deliver(&dir, None, ""));
        assert!(!dir.join("1.socket").exists());

        let _older = UnixListener::bind(dir.join("9.socket")).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let listener = UnixListener::bind(dir.join("2.socket")).unwrap();
        let thread = std::thread::spawn(move || {
            let mut results = Vec::new();
            for _ in 0..2 {
                let mut stream = listener.accept().unwrap().0;
                results.push(receive(&mut stream).unwrap());
                stream.write_all(&[1]).unwrap();
            }
            results
        });
        assert!(deliver(&dir, Some(Path::new("/中 文")), "憑證"));
        assert!(deliver(&dir, None, ""));
        let expected = [
            ("憑證".to_owned(), Some(PathBuf::from("/中 文"))),
            (String::new(), None),
        ];
        assert_eq!(thread.join().unwrap(), expected);
        fs::remove_dir_all(dir).unwrap();
    }
}
