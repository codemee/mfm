//! X11 的檔案拖放（XDND 第 5 版）：拖出去的那一方。
//!
//! 滑鼠由 winit 的視窗占用，無法另外接管，所以定時查詢滑鼠位置與按鍵。
//!
//! 拖進視窗的檔案由 winit 接收，再由 `dragdrop::external` 接手。無法用 `XdndProxy` 改送到
//! 自己的視窗，因為 GTK 4 從第二個訊息起就會忽略它。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use eframe::egui::{Pos2, pos2};
use x11rb::connection::Connection;
use x11rb::protocol::shape::SK;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _,
    CreateGCAux, CreateWindowAux, EventMask, ImageFormat, KeyButMask, PropMode, Rectangle, Window,
    WindowClass,
};
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use super::clipboard::{self, Formats};
use super::x11::{Client, Result};
use super::{Pixels, dragdrop};
use crate::dnd::Keys;

const VERSION: u32 = 5;
/// 查詢滑鼠的間隔。
const STEP: Duration = Duration::from_millis(12);
/// 對方沒有回應時，等這麼久就放棄。
const PATIENCE: Duration = Duration::from_secs(5);
/// 圖示與滑鼠的距離。
const OFFSET: i16 = 12;

/// 從 mfm 拖到某個視窗上時，對方的回覆。
#[derive(Clone, Copy, Default)]
struct Status {
    window: Window,
    /// 送出位置之後還沒回覆。
    waiting: bool,
    accepted: bool,
}

pub struct Dnd {
    client: Arc<Client>,
    /// 主視窗。
    window: Window,
    status: Mutex<Status>,
    offered: Mutex<Formats>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}

impl Dnd {
    pub fn new(client: Arc<Client>, window: Window) -> Arc<Self> {
        Arc::new(Self {
            client,
            window,
            status: Mutex::default(),
            offered: Mutex::default(),
        })
    }

    /// 滑鼠在主視窗裡的位置與按著的按鍵。
    pub fn pointer(&self) -> Result<(Pos2, Keys)> {
        let connection = &self.client.connection;
        let pointer = connection.query_pointer(self.window)?.reply()?;
        let scale = clipboard::context().map_or(1.0, |ctx| ctx.pixels_per_point());
        let at = pos2(f32::from(pointer.win_x), f32::from(pointer.win_y)) / scale;
        Ok((at, keys(pointer.mask)))
    }

    /// 拖曳中提供的內容。
    pub fn offered(&self) -> Formats {
        lock(&self.offered).clone()
    }

    fn send(&self, window: Window, kind: Atom, data: [u32; 5]) -> Result<()> {
        let to = self
            .client
            .window_property(window, self.client.atoms.XdndProxy);
        let event = ClientMessageEvent::new(32, window, kind, data);
        self.client.connection.send_event(
            false,
            to.unwrap_or(window),
            EventMask::NO_EVENT,
            event,
        )?;
        self.client.connection.flush()?;
        Ok(())
    }

    /// 對方的回覆。
    pub fn message(&self, event: &ClientMessageEvent) {
        if event.format != 32 {
            return;
        }
        let data = event.data.as_data32();
        if event.type_ == self.client.atoms.XdndStatus {
            let mut status = lock(&self.status);
            if status.window == data[0] {
                status.waiting = false;
                status.accepted = data[1] & 1 != 0;
            }
        } else if event.type_ == self.client.atoms.XdndFinished {
            *lock(&self.offered) = Formats::default();
        }
    }

    /// 開始拖出檔案。
    pub fn drag(self: &Arc<Self>, paths: Vec<PathBuf>) {
        let this = self.clone();
        std::thread::spawn(move || {
            let icon = dragdrop::icon(&paths).and_then(|icon| this.client.show_icon(icon).ok());
            let _ = this.run(&paths, icon);
            if let Some(icon) = icon {
                let _ = this.client.connection.destroy_window(icon);
                let _ = this.client.connection.flush();
            }
        });
    }

    fn run(&self, paths: &[PathBuf], icon: Option<Window>) -> Result<()> {
        let Client {
            connection,
            atoms,
            root,
            window: own,
            ..
        } = &*self.client;
        let (root, own) = (*root, *own);
        let formats = Formats::new(paths, false);
        let types: Vec<Atom> = formats
            .names()
            .map(|name| self.client.atom(name))
            .collect::<Result<_>>()?;
        let actions = [atoms.XdndActionCopy, atoms.XdndActionMove];
        for (property, values) in [
            (atoms.XdndTypeList, &types[..]),
            (atoms.XdndActionList, &actions),
        ] {
            let kind = AtomEnum::ATOM;
            connection.change_property32(PropMode::REPLACE, own, property, kind, values)?;
        }
        *lock(&self.offered) = formats;
        connection.set_selection_owner(own, atoms.XdndSelection, CURRENT_TIME)?;
        *lock(&self.status) = Status::default();

        let escape = self.client.escape_key()?;
        let mut sent = None;
        loop {
            let pointer = connection.query_pointer(root)?.reply()?;
            let (x, y) = (pointer.root_x, pointer.root_y);
            let pressed = pointer.mask.contains(KeyButMask::BUTTON1);
            let window = self.client.aware_window(x, y)?;
            let current = lock(&self.status).window;
            if window != current {
                if current != NONE {
                    self.send(current, atoms.XdndLeave, [own, 0, 0, 0, 0])?;
                }
                *lock(&self.status) = Status {
                    window,
                    ..Status::default()
                };
                sent = None;
                if window != NONE {
                    let more = u32::from(types.len() > 3);
                    let first = |i: usize| types.get(i).copied().unwrap_or(NONE);
                    let data = [own, VERSION << 24 | more, first(0), first(1), first(2)];
                    self.send(window, atoms.XdndEnter, data)?;
                }
            }
            if escape.is_some_and(|key| self.client.is_pressed(key).unwrap_or(false)) {
                if window != NONE {
                    self.send(window, atoms.XdndLeave, [own, 0, 0, 0, 0])?;
                }
                break;
            }
            let wanted = match keys(pointer.mask) {
                Keys { ctrl: true, .. } => atoms.XdndActionCopy,
                _ => atoms.XdndActionMove,
            };
            let position = (x, y, wanted);
            // 前一次還沒回覆時先不送，慢的程式才不會越積越多
            let ready = !lock(&self.status).waiting;
            if window != NONE && ready && (sent != Some(position)) {
                lock(&self.status).waiting = true;
                sent = Some(position);
                let at = (x as u16 as u32) << 16 | y as u16 as u32;
                self.send(
                    window,
                    atoms.XdndPosition,
                    [own, 0, at, CURRENT_TIME, wanted],
                )?;
            }
            if !pressed {
                return self.release(window);
            }
            if let Some(icon) = icon {
                let at = ConfigureWindowAux::new()
                    .x(i32::from(x + OFFSET))
                    .y(i32::from(y + OFFSET));
                connection.configure_window(icon, &at)?;
                connection.flush()?;
            }
            std::thread::sleep(STEP);
        }
        *lock(&self.offered) = Formats::default();
        Ok(())
    }

    /// 放開滑鼠：等對方回覆最後的位置，再決定放下或取消。
    fn release(&self, window: Window) -> Result<()> {
        let (own, atoms) = (self.client.window, &self.client.atoms);
        if window == NONE {
            *lock(&self.offered) = Formats::default();
            return Ok(());
        }
        let deadline = Instant::now() + PATIENCE;
        while lock(&self.status).waiting && Instant::now() < deadline {
            std::thread::sleep(STEP);
        }
        let status = *lock(&self.status);
        if status.accepted && !status.waiting {
            // 內容保留到對方讀完
            self.send(window, atoms.XdndDrop, [own, 0, CURRENT_TIME, 0, 0])
        } else {
            *lock(&self.offered) = Formats::default();
            self.send(window, atoms.XdndLeave, [own, 0, 0, 0, 0])
        }
    }
}

fn keys(mask: KeyButMask) -> Keys {
    Keys {
        ctrl: mask.contains(KeyButMask::CONTROL),
        shift: mask.contains(KeyButMask::SHIFT),
    }
}

/// 圖案中不透明的部分，每一列連續的像素是一個長方形。
fn opaque(pixels: &[u8], width: u16) -> Vec<Rectangle> {
    let mut found: Vec<Rectangle> = Vec::new();
    for (i, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (
            (i % usize::from(width)) as i16,
            (i / usize::from(width)) as i16,
        );
        if pixel[3] < 128 {
            continue;
        }
        match found.last_mut() {
            Some(last) if last.y == y && last.x + last.width as i16 == x => last.width += 1,
            _ => found.push(Rectangle {
                x,
                y,
                width: 1,
                height: 1,
            }),
        }
    }
    found
}

impl Client {
    fn window_property(&self, window: Window, property: Atom) -> Option<Window> {
        let cookie = self
            .connection
            .get_property(false, window, property, AtomEnum::WINDOW, 0, 1);
        cookie.ok()?.reply().ok()?.value32()?.next()
    }

    fn atoms_property(&self, window: Window, property: Atom) -> Vec<Atom> {
        let cookie = self
            .connection
            .get_property(false, window, property, AtomEnum::ATOM, 0, 1024);
        cookie
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| Some(r.value32()?.collect()))
            .unwrap_or_default()
    }

    /// 這個位置上可以接收拖放的視窗。
    fn aware_window(&self, x: i16, y: i16) -> Result<Window> {
        let mut window = self.root;
        loop {
            let found = self
                .connection
                .translate_coordinates(self.root, window, x, y)?;
            window = found.reply()?.child;
            if window == NONE || !self.atoms_property(window, self.atoms.XdndAware).is_empty() {
                return Ok(window);
            }
        }
    }

    fn escape_key(&self) -> Result<Option<u8>> {
        const ESCAPE: u32 = 0xFF1B;
        let setup = self.connection.setup();
        let (first, count) = (setup.min_keycode, setup.max_keycode - setup.min_keycode + 1);
        let map = self
            .connection
            .get_keyboard_mapping(first, count)?
            .reply()?;
        let per_key = usize::from(map.keysyms_per_keycode).max(1);
        let index = map.keysyms.iter().position(|&symbol| symbol == ESCAPE);
        Ok(index.map(|i| first + (i / per_key) as u8))
    }

    fn is_pressed(&self, key: u8) -> Result<bool> {
        let keys = self.connection.query_keymap()?.reply()?.keys;
        Ok(keys[usize::from(key / 8)] & 1 << (key % 8) != 0)
    }

    /// 跟著滑鼠的圖示；沒有半透明視窗可用時不顯示。
    fn show_icon(&self, (width, height, mut pixels): Pixels) -> Result<Window> {
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let connection = &self.connection;
        let screen = connection
            .setup()
            .roots
            .iter()
            .find(|s| s.root == self.root);
        let visual = screen
            .and_then(|s| s.allowed_depths.iter().find(|d| d.depth == 32))
            .and_then(|d| d.visuals.first())
            .ok_or("沒有半透明的視窗")?
            .visual_id;
        let (width, height) = (width as u16, height as u16);
        let colors = connection.generate_id()?;
        connection.create_colormap(ColormapAlloc::NONE, colors, self.root, visual)?;
        let window = connection.generate_id()?;
        let look = CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(0)
            .border_pixel(0)
            .colormap(colors);
        // 先放在畫面外，第一次移動時才出現
        connection.create_window(
            32,
            window,
            self.root,
            -1000,
            -1000,
            width,
            height,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &look,
        )?;
        // 滑鼠穿過圖示，才找得到底下的視窗
        let region = connection.generate_id()?;
        connection.xfixes_create_region(region, &[])?;
        connection.xfixes_set_window_shape_region(window, SK::INPUT, 0, 0, region)?;
        connection.xfixes_destroy_region(region)?;
        // 桌面沒有合成器時透明的部分會變成黑色，改成裁掉
        let manager = self.atom(&format!("_NET_WM_CM_S{}", self.screen))?;
        if connection.get_selection_owner(manager)?.reply()?.owner == NONE {
            let region = connection.generate_id()?;
            connection.xfixes_create_region(region, &opaque(&pixels, width))?;
            connection.xfixes_set_window_shape_region(window, SK::BOUNDING, 0, 0, region)?;
            connection.xfixes_destroy_region(region)?;
        }
        // 圖案設成背景，視窗被蓋住後不必自己重畫
        let pixmap = connection.generate_id()?;
        connection.create_pixmap(32, pixmap, window, width, height)?;
        let context = connection.generate_id()?;
        connection.create_gc(context, pixmap, &CreateGCAux::new())?;
        connection.put_image(
            ImageFormat::Z_PIXMAP,
            pixmap,
            context,
            width,
            height,
            0,
            0,
            0,
            32,
            &pixels,
        )?;
        let background = x11rb::protocol::xproto::ChangeWindowAttributesAux::new();
        connection.change_window_attributes(window, &background.background_pixmap(pixmap))?;
        connection.free_gc(context)?;
        connection.free_pixmap(pixmap)?;
        connection.free_colormap(colors)?;
        connection.map_window(window)?;
        connection.flush()?;
        Ok(window)
    }
}
