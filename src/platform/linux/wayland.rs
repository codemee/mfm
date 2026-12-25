//! Wayland 的剪貼簿。
//!
//! 只有取得鍵盤焦點的程式能讀寫剪貼簿，而且認的是連線，所以必須共用 winit 的連線，
//! 不能自己另外開一條。事件排進自己的佇列，不影響 winit。

use std::ffi::c_void;
use std::io::{PipeReader, PipeWriter, Read, Write, pipe};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use wayland_client::backend::{Backend as Display, WaylandError};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_data_device, wl_data_device_manager, wl_data_offer, wl_data_source, wl_keyboard, wl_pointer,
    wl_registry, wl_seat,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, event_created_child,
};

use super::clipboard::{Backend, Formats, Source, TIMEOUT, selection_changed};

enum Request {
    Offer(Formats),
    Stop,
}

pub struct Clipboard {
    /// 要交給背景執行緒的工作；寫入管線把它叫醒。
    requests: Mutex<(Vec<Request>, PipeWriter)>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// 只有自己認得的格式，用來分辨剪貼簿的內容是不是自己放的。
fn own_format() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| format!("application/x-mfm-{}", std::process::id()))
}

/// `display` 是 winit 的連線，在 [`Backend::stop`] 之前必須有效。
pub fn start(display: NonNull<c_void>) -> Option<&'static Clipboard> {
    static CLIPBOARD: OnceLock<Clipboard> = OnceLock::new();
    // SAFETY: 關閉連線之前會呼叫 `stop`，背景執行緒結束後就不再使用
    let connection =
        Connection::from_backend(unsafe { Display::from_foreign_display(display.as_ptr().cast()) });
    let (globals, queue) = registry_queue_init::<State>(&connection).ok()?;
    let handle = queue.handle();
    let seat: wl_seat::WlSeat = globals.bind(&handle, 1..=5, ()).ok()?;
    let manager: wl_data_device_manager::WlDataDeviceManager =
        globals.bind(&handle, 1..=3, ()).ok()?;
    let device = manager.get_data_device(&seat, &handle, ());
    let (wake, waker) = pipe().ok()?;
    let clipboard = CLIPBOARD.get_or_init(|| Clipboard {
        requests: Mutex::new((Vec::new(), waker)),
        thread: Mutex::new(None),
    });
    let state = State {
        connection,
        manager,
        device,
        serial: 0,
        drag: None,
    };
    let thread = std::thread::Builder::new()
        .name("clipboard".into())
        .spawn(move || run(clipboard, state, queue, wake))
        .ok()?;
    *clipboard.thread.lock().ok()? = Some(thread);
    Some(clipboard)
}

impl Clipboard {
    fn request(&self, request: Request) {
        if let Ok(mut requests) = self.requests.lock() {
            requests.0.push(request);
            let _ = requests.1.write_all(&[0]);
        }
    }
}

impl Backend for &'static Clipboard {
    fn offer(&self, formats: Formats) {
        self.request(Request::Offer(formats));
    }

    fn stop(&self) {
        self.request(Request::Stop);
        let thread = self.thread.lock().ok().and_then(|mut t| t.take());
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

/// 等到其中一個可以讀取；回傳各自是否就緒。
fn wait<const N: usize>(files: [BorrowedFd; N], deadline: Option<Instant>) -> Option<[bool; N]> {
    let mut polls = files.map(|file| libc::pollfd {
        fd: file.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    });
    loop {
        let timeout = deadline.map_or(-1, |deadline| {
            let left = deadline.saturating_duration_since(Instant::now());
            left.as_millis() as libc::c_int
        });
        // SAFETY: 指標與數量來自同一個陣列
        match unsafe { libc::poll(polls.as_mut_ptr(), N as libc::nfds_t, timeout) } {
            0 => return None,
            n if n > 0 => return Some(polls.map(|p| p.revents != 0)),
            _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
            _ => return None,
        }
    }
}

fn run(
    clipboard: &Clipboard,
    mut state: State,
    mut queue: EventQueue<State>,
    mut wake: PipeReader,
) {
    let handle = queue.handle();
    loop {
        // 先處理收到的事件，操作才會帶著最新的序號，否則會被當成過期的要求
        if queue.dispatch_pending(&mut state).is_err() {
            return;
        }
        let requests = match clipboard.requests.lock() {
            Ok(mut requests) => std::mem::take(&mut requests.0),
            Err(_) => return,
        };
        for request in requests {
            match request {
                Request::Offer(formats) => state.offer(formats, &handle),
                Request::Stop => return,
            }
        }
        if state.connection.flush().is_err() {
            return;
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let Some([display, woken]) = wait([guard.connection_fd(), wake.as_fd()], None) else {
            return;
        };
        if display {
            match guard.read() {
                Ok(_) => {}
                // 被其他執行緒先讀走了
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => return,
            }
        } else {
            drop(guard);
        }
        if woken && wake.read(&mut [0; 64]).is_err() {
            return;
        }
    }
}

struct State {
    connection: Connection,
    manager: wl_data_device_manager::WlDataDeviceManager,
    device: wl_data_device::WlDataDevice,
    /// 最近一次操作的序號，寫入剪貼簿時要附上。
    serial: u32,
    /// 其他程式拖曳到視窗上的內容；目前沒有使用，離開時要釋放。
    drag: Option<Offer>,
}

impl State {
    fn offer(&self, formats: Formats, handle: &QueueHandle<Self>) {
        if formats.is_empty() {
            return self.device.set_selection(None, self.serial);
        }
        let source = self.manager.create_data_source(handle, formats.clone());
        for name in formats.names().chain([own_format()]) {
            source.offer(name.to_owned());
        }
        self.device.set_selection(Some(&source), self.serial);
    }
}

/// 其他程式提供的內容；用完要告訴視窗系統。
struct Offer {
    offer: wl_data_offer::WlDataOffer,
    connection: Connection,
}

impl Drop for Offer {
    fn drop(&mut self) {
        self.offer.destroy();
    }
}

impl Source for Offer {
    fn formats(&self) -> Vec<String> {
        let formats = self.offer.data::<Mutex<Vec<String>>>();
        formats
            .and_then(|f| Some(f.lock().ok()?.clone()))
            .unwrap_or_default()
    }

    fn read(&self, format: &str) -> Option<Vec<u8>> {
        let (mut reader, writer) = pipe().ok()?;
        self.offer.receive(format.to_owned(), writer.as_fd());
        self.connection.flush().ok()?;
        // 自己這一端不關，就永遠讀不到結尾
        drop(writer);
        let deadline = Instant::now() + TIMEOUT;
        let mut data = Vec::new();
        let mut buffer = [0; 8192];
        loop {
            wait([reader.as_fd()], Some(deadline))?;
            match reader.read(&mut buffer).ok()? {
                0 => return Some(data),
                count => data.extend_from_slice(&buffer[..count]),
            }
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_data_device::WlDataDevice,
        event: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let wrap = |offer| Offer {
            offer,
            connection: state.connection.clone(),
        };
        match event {
            wl_data_device::Event::Selection { id } => {
                let offer = id.map(wrap);
                // 自己放的內容已經記著了
                if !offer
                    .as_ref()
                    .is_some_and(|o| o.formats().iter().any(|f| f == own_format()))
                {
                    selection_changed(offer);
                }
            }
            wl_data_device::Event::Enter { id, .. } => state.drag = id.map(wrap),
            wl_data_device::Event::Leave | wl_data_device::Event::Drop => state.drag = None,
            _ => {}
        }
    }

    event_created_child!(State, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, Mutex::default()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, Mutex<Vec<String>>> for State {
    fn event(
        _: &mut Self,
        _: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        formats: &Mutex<Vec<String>>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let (wl_data_offer::Event::Offer { mime_type }, Ok(mut formats)) =
            (event, formats.lock())
        {
            formats.push(mime_type);
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, Formats> for State {
    fn event(
        _: &mut Self,
        source: &wl_data_source::WlDataSource,
        event: wl_data_source::Event,
        formats: &Formats,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_source::Event::Send { mime_type, fd } => {
                let data = formats.get(&mime_type).unwrap_or_default().to_vec();
                // 對方可能讀得很慢，不能擋住其他事件
                std::thread::spawn(move || {
                    let _ = std::fs::File::from(fd).write_all(&data);
                });
            }
            // 剪貼簿換成別的內容了
            wl_data_source::Event::Cancelled => source.destroy(),
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        handle: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        {
            // 只用來取得操作的序號
            if capabilities.contains(wl_seat::Capability::Keyboard) {
                seat.get_keyboard(handle, ());
            }
            if capabilities.contains(wl_seat::Capability::Pointer) {
                seat.get_pointer(handle, ());
            }
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Enter { serial, .. } | wl_keyboard::Event::Key { serial, .. } => {
                state.serial = serial;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_pointer::Event::Button { serial, .. } = event {
            state.serial = serial;
        }
    }
}

impl Dispatch<wl_data_device_manager::WlDataDeviceManager, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_data_device_manager::WlDataDeviceManager,
        _: wl_data_device_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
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
