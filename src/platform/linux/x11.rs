//! X11 的剪貼簿（拖放在 `xdnd.rs`）：自己開一條連線，用一個看不見的視窗提供與接收內容。

use std::os::fd::{AsFd, AsRawFd};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use eframe::egui::Pos2;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::Event;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, Property,
    SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use super::clipboard::{Backend, Formats, Source, TIMEOUT, selection_changed};
use super::xdnd::Dnd;
use crate::dnd::Keys;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

x11rb::atom_manager! {
    pub Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        INCR,
        ATOM,
        MFM_SELECTION,
        XdndActionCopy,
        XdndActionList,
        XdndActionMove,
        XdndAware,
        XdndDrop,
        XdndEnter,
        XdndFinished,
        XdndLeave,
        XdndPosition,
        XdndProxy,
        XdndSelection,
        XdndStatus,
        XdndTypeList,
    }
}

pub struct Client {
    pub connection: RustConnection,
    pub screen: usize,
    pub root: Window,
    pub window: Window,
    pub atoms: Atoms,
}

impl Client {
    pub fn new() -> Result<Self> {
        let (connection, screen) = x11rb::connect(None)?;
        let root = connection.setup().roots[screen].root;
        let window = connection.generate_id()?;
        connection.create_window(
            0,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        let atoms = Atoms::new(&connection)?.reply()?;
        connection.flush()?;
        Ok(Self {
            connection,
            screen,
            root,
            window,
            atoms,
        })
    }

    pub fn atom(&self, name: &str) -> Result<Atom> {
        let cookie = self.connection.intern_atom(false, name.as_bytes())?;
        Ok(cookie.reply()?.atom)
    }

    fn event_before(&self, deadline: Instant) -> Result<Event> {
        loop {
            if let Some(event) = self.connection.poll_for_event()? {
                return Ok(event);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            let mut poll = libc::pollfd {
                fd: self.connection.stream().as_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: 只傳入一個有效的結構
            if left.is_zero() || unsafe { libc::poll(&mut poll, 1, left.as_millis() as _) } == 0 {
                return Err("逾時".into());
            }
        }
    }

    /// 取出對方放在屬性裡的內容，並刪除屬性。
    fn take_property(&self) -> Result<(Atom, Vec<u8>)> {
        let property = self.atoms.MFM_SELECTION;
        let cookie = self.connection.get_property(
            true,
            self.window,
            property,
            AtomEnum::ANY,
            0,
            u32::MAX / 4,
        )?;
        let reply = cookie.reply()?;
        Ok((reply.type_, reply.value))
    }

    /// 向擁有 `selection` 的程式要一種格式的內容。
    pub fn request(&self, selection: Atom, target: Atom) -> Result<Vec<u8>> {
        let property = self.atoms.MFM_SELECTION;
        self.connection.convert_selection(
            self.window,
            selection,
            target,
            property,
            CURRENT_TIME,
        )?;
        self.connection.flush()?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Event::SelectionNotify(event) = self.event_before(deadline)? {
                if event.property == NONE {
                    return Err("沒有這種格式".into());
                }
                break;
            }
        }
        let (kind, data) = self.take_property()?;
        if kind != self.atoms.INCR {
            return Ok(data);
        }
        // 內容很大時分段傳送：每次刪除屬性後，對方放進下一段，空的代表結束
        self.connection.flush()?;
        let mut data = Vec::new();
        loop {
            if let Event::PropertyNotify(event) = self.event_before(deadline)?
                && event.state == Property::NEW_VALUE
                && event.atom == property
            {
                let (_, part) = self.take_property()?;
                self.connection.flush()?;
                if part.is_empty() {
                    return Ok(data);
                }
                data.extend(part);
            }
        }
    }
}

/// 其他程式放的內容；每次讀取使用自己的連線，不和主要的事件混在一起。
struct Remote;

impl Source for Remote {
    fn formats(&self) -> Vec<String> {
        let formats = || -> Result<Vec<String>> {
            let client = Client::new()?;
            let targets = client.request(client.atoms.CLIPBOARD, client.atoms.TARGETS)?;
            let atoms = targets
                .as_chunks::<4>()
                .0
                .iter()
                .map(|bytes| u32::from_ne_bytes(*bytes));
            let mut names = Vec::new();
            for atom in atoms {
                if let Ok(reply) = client.connection.get_atom_name(atom)?.reply() {
                    names.push(String::from_utf8_lossy(&reply.name).into_owned());
                }
            }
            Ok(names)
        };
        formats().unwrap_or_default()
    }

    fn read(&self, format: &str) -> Option<Vec<u8>> {
        let client = Client::new().ok()?;
        client
            .request(client.atoms.CLIPBOARD, client.atom(format).ok()?)
            .ok()
    }
}

pub struct Clipboard {
    client: Arc<Client>,
    offered: Arc<Mutex<Formats>>,
    dnd: Arc<Dnd>,
}

/// `window` 是主視窗。
pub fn start(window: Window) -> Option<Clipboard> {
    let client = Arc::new(Client::new().ok()?);
    let connection = &client.connection;
    connection.prefetch_maximum_request_bytes();
    connection.xfixes_query_version(5, 0).ok()?.reply().ok()?;
    let mask = SelectionEventMask::SET_SELECTION_OWNER
        | SelectionEventMask::SELECTION_WINDOW_DESTROY
        | SelectionEventMask::SELECTION_CLIENT_CLOSE;
    connection
        .xfixes_select_selection_input(client.window, client.atoms.CLIPBOARD, mask)
        .ok()?;
    connection.flush().ok()?;
    let owner = connection.get_selection_owner(client.atoms.CLIPBOARD);
    if owner.ok()?.reply().ok()?.owner != NONE {
        selection_changed(Some(Remote));
    }
    let offered = Arc::new(Mutex::new(Formats::default()));
    let dnd = Dnd::new(client.clone(), window);
    let clipboard = Clipboard {
        dnd: dnd.clone(),
        client: client.clone(),
        offered: offered.clone(),
    };
    std::thread::Builder::new()
        .name("clipboard".into())
        .spawn(move || {
            while let Ok(event) = client.connection.wait_for_event() {
                match event {
                    Event::XfixesSelectionNotify(event) if event.owner == NONE => {
                        selection_changed(None::<Remote>);
                    }
                    // 自己放的內容已經記著了
                    Event::XfixesSelectionNotify(event) if event.owner != client.window => {
                        selection_changed(Some(Remote));
                    }
                    Event::SelectionRequest(event) => {
                        let dragging = event.selection == client.atoms.XdndSelection;
                        let formats = if dragging {
                            dnd.offered()
                        } else {
                            offered.lock().map(|f| f.clone()).unwrap_or_default()
                        };
                        let _ = answer(&client, &formats, &event);
                    }
                    Event::ClientMessage(event) => {
                        dnd.message(&event);
                    }
                    _ => {}
                }
            }
        })
        .ok()?;
    Some(clipboard)
}

/// 回答其他程式的讀取要求。
fn answer(client: &Client, formats: &Formats, event: &SelectionRequestEvent) -> Result<()> {
    let connection = &client.connection;
    // 舊程式不指定屬性，規定改用格式的名稱
    let property = if event.property == NONE {
        event.target
    } else {
        event.property
    };
    let mut given = NONE;
    if event.target == client.atoms.TARGETS {
        let mut targets = vec![client.atoms.TARGETS];
        for name in formats.names() {
            targets.push(client.atom(name)?);
        }
        connection.change_property32(
            PropMode::REPLACE,
            event.requestor,
            property,
            client.atoms.ATOM,
            &targets,
        )?;
        given = property;
    } else {
        let name = connection.get_atom_name(event.target)?.reply()?.name;
        if let Some(data) = formats.get(&String::from_utf8_lossy(&name)) {
            // 超過一次能傳送的大小（通常是 16 MB）就當成沒有這種格式
            if data.len() + 64 < connection.maximum_request_bytes() {
                connection.change_property8(
                    PropMode::REPLACE,
                    event.requestor,
                    property,
                    event.target,
                    data,
                )?;
                given = property;
            }
        }
    }
    let reply = SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: event.time,
        requestor: event.requestor,
        selection: event.selection,
        target: event.target,
        property: given,
    };
    connection.send_event(false, event.requestor, EventMask::NO_EVENT, reply)?;
    connection.flush()?;
    Ok(())
}

impl Backend for Clipboard {
    fn drag(&self, paths: Vec<PathBuf>) {
        self.dnd.drag(paths);
    }

    fn pointer(&self) -> Option<(Pos2, Keys)> {
        self.dnd.pointer().ok()
    }

    fn offer(&self, formats: Formats) {
        let owner = if formats.is_empty() {
            NONE
        } else {
            self.client.window
        };
        if let Ok(mut offered) = self.offered.lock() {
            *offered = formats;
        }
        let connection = &self.client.connection;
        let _ = connection.set_selection_owner(owner, self.client.atoms.CLIPBOARD, CURRENT_TIME);
        let _ = connection.flush();
    }
}
