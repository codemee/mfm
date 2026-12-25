//! Wayland 的剪貼簿與檔案拖放。
//!
//! 只有取得鍵盤焦點的程式能讀寫剪貼簿，而且認的是連線，所以必須共用 winit 的連線，
//! 不能自己另外開一條。事件排進自己的佇列，不影響 winit。

use std::ffi::c_void;
use std::io::{PipeReader, PipeWriter, Read, Write, pipe};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use eframe::egui::{Pos2, pos2};
use wayland_client::backend::{Backend as Display, ObjectId, WaylandError};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_data_device, wl_data_device_manager, wl_data_offer,
    wl_data_source, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child,
};

use wayland_client::protocol::wl_data_device_manager::DndAction;

use super::clipboard::{
    self, Backend, Formats, Source, TIMEOUT, URIS, parse_uris, selection_changed,
};
use super::{Pixels, dragdrop};
use crate::dnd::{self, Effect, Keys};

enum Request {
    Offer(Formats),
    Drag(Vec<PathBuf>, Option<Pixels>),
    /// 讀完拖到視窗上的檔案；第一個值是哪一次拖曳。
    Dragged(u32, Vec<PathBuf>),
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
pub fn start(display: NonNull<c_void>, surface: NonNull<c_void>) -> Option<&'static Clipboard> {
    static CLIPBOARD: OnceLock<Clipboard> = OnceLock::new();
    // SAFETY: 關閉連線之前會呼叫 `stop`，背景執行緒結束後就不再使用
    let connection =
        Connection::from_backend(unsafe { Display::from_foreign_display(display.as_ptr().cast()) });
    // SAFETY: 主視窗的表面在 `stop` 之前都有效，而且屬於同一條連線
    let id =
        unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), surface.as_ptr().cast()) };
    let window = wl_surface::WlSurface::from_id(&connection, id.ok()?).ok()?;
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
        clipboard,
        connection,
        window,
        compositor: globals.bind(&handle, 1..=4, ()).ok(),
        shm: globals.bind(&handle, 1..=1, ()).ok(),
        manager,
        device,
        serial: 0,
        pressed: None,
        dragging: Vec::new(),
        drag_source: None,
        icon: None,
        target: None,
        dropped: None,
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

    fn drag(&self, paths: Vec<PathBuf>) {
        let clipboard = *self;
        // 讀取圖示檔不能擋住畫面
        std::thread::spawn(move || {
            let icon = dragdrop::icon(&paths);
            clipboard.request(Request::Drag(paths, icon));
        });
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
                Request::Drag(paths, icon) => state.start_drag(paths, icon, &handle),
                Request::Dragged(serial, paths) => state.loaded(serial, paths),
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

/// 正在主視窗上方拖曳的內容。
struct Target {
    offer: Arc<Offer>,
    serial: u32,
    at: Pos2,
    /// 讀完之前為 `None`。
    paths: Option<Vec<PathBuf>>,
    /// 視窗系統依按鍵與雙方的意願決定的動作。
    action: DndAction,
    /// 上次回覆的內容：能不能放，以及沒有按鍵時想要的動作。
    replied: Option<(bool, DndAction)>,
}

impl Target {
    /// 決定出來的動作和想要的不同，代表使用者按著按鍵，或來源只允許這一種。
    fn keys(&self) -> Keys {
        match self.replied {
            Some((_, wanted)) if self.action != wanted => match self.action {
                DndAction::Copy => dragdrop::COPY,
                DndAction::Move => dragdrop::MOVE,
                _ => Keys::default(),
            },
            _ => Keys::default(),
        }
    }

    fn update(&mut self) {
        let (accepted, wanted) = match &self.paths {
            // 還不知道是什麼檔案，先接受，太快放下時才不會被取消
            None => (true, DndAction::Move),
            Some(paths) => {
                let wanted = match dnd::hover(self.at, paths, Keys::default()) {
                    Some(Effect::Copy | Effect::Link) => DndAction::Copy,
                    // 預設不能放（例如原來的資料夾）時，按住 Ctrl 仍然可以複製
                    Some(Effect::Move) | None => DndAction::Move,
                };
                (true, wanted)
            }
        };
        let accepted = match &self.paths {
            Some(paths) => dragdrop::hover(self.at, paths, self.keys()).is_some(),
            None => accepted,
        };
        let previous = self.replied.replace((accepted, wanted));
        let offer = &self.offer.offer;
        if previous.map(|p| p.0) != Some(accepted) {
            offer.accept(self.serial, accepted.then(|| URIS.to_owned()));
        }
        if previous.map(|p| p.1) != Some(wanted) && offer.version() >= 3 {
            offer.set_actions(DndAction::Copy | DndAction::Move, wanted);
        }
    }

    fn finish(mut self) {
        let keys = self.keys();
        let paths = self.paths.take().unwrap_or_default();
        let effect = dragdrop::drop_at(self.at, paths, keys);
        let accepted = self.replied.is_some_and(|(accepted, _)| accepted);
        // 沒有接受時不能通知完成，否則視窗系統會當成錯誤而中斷連線
        if effect.is_some()
            && accepted
            && self.offer.offer.version() >= 3
            && matches!(self.action, DndAction::Copy | DndAction::Move)
        {
            self.offer.offer.finish();
        }
    }
}

struct State {
    clipboard: &'static Clipboard,
    connection: Connection,
    window: wl_surface::WlSurface,
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    manager: wl_data_device_manager::WlDataDeviceManager,
    device: wl_data_device::WlDataDevice,
    /// 最近一次操作的序號，寫入剪貼簿時要附上。
    serial: u32,
    /// 按著滑鼠左鍵時，按下那一刻的序號；開始拖曳時要附上。
    pressed: Option<u32>,
    /// 從 mfm 拖出去的檔案。
    dragging: Vec<PathBuf>,
    drag_source: Option<wl_data_source::WlDataSource>,
    icon: Option<wl_surface::WlSurface>,
    target: Option<Target>,
    /// 已經放下，但檔案清單還沒讀完。
    dropped: Option<Target>,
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

    fn start_drag(
        &mut self,
        paths: Vec<PathBuf>,
        icon: Option<Pixels>,
        handle: &QueueHandle<Self>,
    ) {
        // 放開得太快時不再開始拖曳
        let Some(serial) = self.pressed.take() else {
            return;
        };
        let formats = Formats::new(&paths, false);
        let source = self.manager.create_data_source(handle, formats.clone());
        for name in formats.names().chain([own_format()]) {
            source.offer(name.to_owned());
        }
        if source.version() >= 3 {
            source.set_actions(DndAction::Copy | DndAction::Move);
        }
        let icon = icon.and_then(|icon| self.draw_icon(icon, handle));
        let surface = icon.as_ref().map(|(surface, _)| surface);
        let device = &self.device;
        device.start_drag(Some(&source), &self.window, surface, serial);
        // 成為拖曳圖示之後才能放上內容
        if let Some((surface, buffer)) = &icon {
            surface.attach(Some(buffer), 12, 12);
            surface.damage(0, 0, i32::MAX, i32::MAX);
            surface.commit();
        }
        self.end_drag();
        self.icon = icon.map(|(surface, _)| surface);
        self.dragging = paths;
        self.drag_source = Some(source);
        dragdrop::drag_started();
    }

    fn end_drag(&mut self) {
        self.dragging.clear();
        if let Some(icon) = self.icon.take() {
            icon.destroy();
        }
    }

    fn draw_icon(
        &self,
        (width, height, mut pixels): Pixels,
        handle: &QueueHandle<Self>,
    ) -> Option<(wl_surface::WlSurface, wl_buffer::WlBuffer)> {
        // RGBA 換成小端序的 ARGB
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        // SAFETY: 名稱是有效的字串；成功時取得新檔案的所有權
        let mut file = unsafe {
            let fd = libc::memfd_create(c"mfm-drag".as_ptr(), libc::MFD_CLOEXEC);
            (fd >= 0).then(|| std::fs::File::from_raw_fd(fd))
        }?;
        file.write_all(&pixels).ok()?;
        let size = pixels.len() as i32;
        let pool = self
            .shm
            .as_ref()?
            .create_pool(file.as_fd(), size, handle, ());
        let (width, height) = (width as i32, height as i32);
        let format = wl_shm::Format::Argb8888;
        let buffer = pool.create_buffer(0, width, height, width * 4, format, handle, ());
        pool.destroy();
        let surface = self.compositor.as_ref()?.create_surface(handle, ());
        Some((surface, buffer))
    }

    /// 檔案拖進視窗。
    fn enter(&mut self, offer: Offer, serial: u32, at: Pos2) {
        let formats = offer.formats();
        if !formats.iter().any(|f| f == URIS) {
            return;
        }
        let offer = Arc::new(offer);
        let own = formats.iter().any(|f| f == own_format());
        let mut target = Target {
            offer: offer.clone(),
            serial,
            at,
            paths: own.then(|| self.dragging.clone()),
            action: DndAction::None,
            replied: None,
        };
        target.update();
        self.target = Some(target);
        if !own {
            let clipboard = self.clipboard;
            std::thread::spawn(move || {
                let paths = offer.read(URIS).map(|data| parse_uris(&data));
                // 先釋放，才能由收到檔案的那一方結束拖曳
                drop(offer);
                clipboard.request(Request::Dragged(serial, paths.unwrap_or_default()));
            });
        }
    }

    fn loaded(&mut self, serial: u32, paths: Vec<PathBuf>) {
        if let Some(mut target) = self.dropped.take_if(|t| t.serial == serial) {
            target.paths = Some(paths);
            target.update();
            target.finish();
        } else if let Some(target) = self.target.as_mut().filter(|t| t.serial == serial) {
            target.paths = Some(paths);
            target.update();
        }
    }

    fn drop_target(&mut self) {
        match self.target.take() {
            Some(target) if target.paths.is_some() => target.finish(),
            waiting => self.dropped = waiting,
        }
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

/// 視窗裡的座標換成 egui 的點；egui 另有自己的縮放比例。
fn position(x: f64, y: f64) -> Pos2 {
    let zoom = clipboard::context().map_or(1.0, |ctx| ctx.zoom_factor());
    pos2(x as f32 / zoom, y as f32 / zoom)
}

delegate_noop!(State: wl_compositor::WlCompositor);
delegate_noop!(State: wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore wl_surface::WlSurface);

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
            wl_data_device::Event::Enter {
                serial, x, y, id, ..
            } => {
                if let Some(offer) = id.map(wrap) {
                    state.enter(offer, serial, position(x, y));
                }
            }
            wl_data_device::Event::Motion { x, y, .. } => {
                if let Some(target) = &mut state.target {
                    target.at = position(x, y);
                    target.update();
                }
            }
            wl_data_device::Event::Drop => state.drop_target(),
            // 放下之後也會收到離開
            wl_data_device::Event::Leave if state.target.take().is_some() => dragdrop::leave(),
            _ => {}
        }
    }

    event_created_child!(State, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, Mutex::default()),
    ]);
}

impl Dispatch<wl_data_offer::WlDataOffer, Mutex<Vec<String>>> for State {
    fn event(
        state: &mut Self,
        offer: &wl_data_offer::WlDataOffer,
        event: wl_data_offer::Event,
        formats: &Mutex<Vec<String>>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_data_offer::Event::Offer { mime_type } => {
                if let Ok(mut formats) = formats.lock() {
                    formats.push(mime_type);
                }
            }
            wl_data_offer::Event::Action {
                dnd_action: WEnum::Value(action),
            } => {
                if let Some(target) = &mut state.target
                    && target.offer.offer == *offer
                {
                    target.action = action;
                    target.update();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_data_source::WlDataSource, Formats> for State {
    fn event(
        state: &mut Self,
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
            // 剪貼簿換成別的內容，或拖曳結束。搬移由放下的那一方完成，這裡不刪除來源
            wl_data_source::Event::Cancelled | wl_data_source::Event::DndFinished => {
                source.destroy();
                if state.drag_source.take_if(|s| s == source).is_some() {
                    state.end_drag();
                }
            }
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
        /// Linux 的左鍵代號。
        const LEFT: u32 = 0x110;
        if let wl_pointer::Event::Button {
            serial,
            button,
            state: pressed,
            ..
        } = event
        {
            state.serial = serial;
            if button == LEFT {
                let pressed = pressed == WEnum::Value(wl_pointer::ButtonState::Pressed);
                state.pressed = pressed.then_some(serial);
            }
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
