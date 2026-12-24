//! 主程式：窗格版面（`egui_dock`）、快捷鍵與動作處理。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, Ui};
use egui_dock::{DockArea, DockState, NodeIndex, NodePath, TabViewer};

use crate::chrome;
use crate::config::Config;
use crate::dnd::{self, Effect, Zone};
use crate::i18n::{fill, t};
use crate::layout;
use crate::platform::{self, ContextMenu, MenuTarget, Shortcut, tip};
use crate::preview::Preview;
use crate::settings::{self, Prefs};
use crate::sidebar::Sidebar;
use crate::tab::{Tab, View};
use crate::thumbs::Thumbs;
use crate::views::{self, Action, Icons};

const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(5);
const STATUS_HEIGHT: f32 = 20.0;
/// 窗格之間與視窗內緣的間距。
const GAP: f32 = 6.0;
const MARGIN: egui::Margin = egui::Margin::same(GAP as i8);

fn home_dir() -> PathBuf {
    directories::UserDirs::new()
        .map(|d| d.home_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 版面調整指令：在 `DockArea` 繪製中無法改版面，先排入佇列。
enum LayoutCommand {
    Add(NodePath),
    Duplicate(NodePath, PathBuf),
    SplitRight(NodePath, PathBuf),
    SplitDown(NodePath, PathBuf),
    ToggleZoom(NodePath),
    Close(u64),
}

struct Viewer<'a> {
    show_hidden: bool,
    cut: &'a HashSet<PathBuf>,
    zoomed: bool,
    /// 這一幀被雙擊的頁籤。
    double_clicked: Option<u64>,
    /// 這一幀畫出來的拖放目標。
    zones: Vec<Zone>,
    icons: &'a mut Icons,
    thumbs: &'a mut Thumbs,
    actions: &'a mut Vec<Action>,
    layout: Vec<LayoutCommand>,
    /// 頁籤關閉按鈕的位置，以及滑鼠是否停在上面。
    crosses: Vec<(egui::Rect, bool)>,
}

/// 側邊欄與預覽窗格的圓角外框，線條與圓角和檔案窗格一致。
/// 靠檔案窗格的那一側不留白，間距由中央區域提供。
fn side_frame(ui: &Ui, outer: egui::Margin) -> egui::Frame {
    let visuals = ui.visuals();
    egui::Frame::new()
        .fill(visuals.faint_bg_color)
        .stroke(visuals.widgets.noninteractive.bg_stroke)
        .corner_radius(5)
        .inner_margin(6)
        .outer_margin(outer)
}

/// 頁籤右側的關閉按鈕。
fn close_rect(tab: egui::Rect) -> egui::Rect {
    egui::Rect::from_center_size(
        egui::pos2(tab.right() - 13.0, tab.center().y),
        egui::vec2(16.0, 16.0),
    )
}

/// 畫出小一點的關閉按鈕。
fn paint_cross(ui: &Ui, rect: egui::Rect, hovered: bool) {
    let painter = ui.painter();
    if hovered {
        painter.rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    let color = if hovered {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    let stroke = egui::Stroke::new(1.0, color);
    let c = rect.center();
    let d = 3.0;
    painter.line_segment([c + egui::vec2(-d, -d), c + egui::vec2(d, d)], stroke);
    painter.line_segment([c + egui::vec2(d, -d), c + egui::vec2(-d, d)], stroke);
}

impl TabViewer for Viewer<'_> {
    type Tab = Tab;

    fn id(&mut self, tab: &mut Tab) -> egui::Id {
        egui::Id::unique(("tab", tab.id))
    }

    fn title(&mut self, tab: &mut Tab) -> egui::WidgetText {
        // 右側的空白留給自己畫的關閉按鈕（內建的太大且無法調整）
        format!("{}      ", tab.title()).into()
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Tab) {
        tab.poll(ui.ctx());
        // 整個頁籤內容代表目前資料夾；之後加入的路徑列與資料夾列蓋在上面
        let whole = self.zones.len();
        self.zones
            .push(Zone::folder(ui.clip_rect(), tab.path.clone()));
        views::pathbar::show(ui, tab, self.show_hidden, &mut self.zones, self.actions);
        // 路徑列可能剛換了資料夾
        self.zones[whole].folder = tab.path.clone();
        ui.separator();
        // 路徑列可能剛換了資料夾
        tab.poll(ui.ctx());
        if let Some(error) = &tab.error {
            ui.colored_label(
                ui.visuals().error_fg_color,
                fill("無法開啟：{error}", &[("error", error.to_string())]),
            );
            return;
        }
        let full = ui.available_rect_before_wrap();
        let split = (full.max.y - STATUS_HEIGHT).max(full.min.y);
        let list = egui::Rect::from_min_max(full.min, egui::pos2(full.max.x, split));
        let status = egui::Rect::from_min_max(egui::pos2(full.min.x, split), full.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| {
            ui.set_clip_rect(list.intersect(ui.clip_rect()));
            match tab.view {
                View::Details => views::details::show(
                    ui,
                    tab,
                    self.show_hidden,
                    self.cut,
                    self.icons,
                    self.actions,
                    &mut self.zones,
                ),
                View::Grid | View::Large => views::grid::show(
                    ui,
                    tab,
                    self.show_hidden,
                    self.cut,
                    self.icons,
                    self.thumbs,
                    self.actions,
                    &mut self.zones,
                ),
            }
        });
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(status)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                if tab.is_loading() && tab.entries.is_empty() {
                    ui.spinner();
                }
                let shown = tab.visible(self.show_hidden).len();
                let mut text = if tab.filter.as_ref().is_some_and(|f| !f.trim().is_empty()) {
                    let total = tab
                        .entries
                        .iter()
                        .filter(|e| self.show_hidden || !e.hidden)
                        .count();
                    fill(
                        "篩選中：{shown} / {total} 個項目",
                        &[("shown", shown.to_string()), ("total", total.to_string())],
                    )
                } else {
                    fill("{shown} 個項目", &[("shown", shown.to_string())])
                };
                if !tab.selected.is_empty() {
                    let count = tab.selected.len().to_string();
                    text += &fill("　已選取 {count} 個", &[("count", count)]);
                }
                if self.zoomed {
                    text += t("　｜　窗格已放大，雙擊頁籤還原");
                }
                ui.add(egui::Label::new(egui::RichText::new(text).weak()).truncate());
            },
        );
    }

    fn on_tab_button(&mut self, tab: &mut Tab, response: &egui::Response) {
        self.zones
            .push(Zone::folder(response.rect, tab.path.clone()));
        let cross = close_rect(response.rect);
        let on_cross = |pos: Option<egui::Pos2>| pos.is_some_and(|p| cross.contains(p));
        let closing = response.clicked() && on_cross(response.interact_pointer_pos());
        if closing || response.middle_clicked() {
            self.layout.push(LayoutCommand::Close(tab.id));
        } else if response.double_clicked() {
            self.double_clicked = Some(tab.id);
        }
        self.crosses.push((cross, on_cross(response.hover_pos())));
    }

    fn context_menu(&mut self, ui: &mut Ui, tab: &mut Tab, path: NodePath) {
        let folder = tab.path.clone();
        let item = |ui: &mut Ui, label: &str, shortcut: &str| {
            let button = egui::Button::new(label).shortcut_text(shortcut);
            let clicked = ui.add(button).clicked();
            if clicked {
                ui.close();
            }
            clicked
        };
        if item(ui, t("加到最愛"), &platform::hint(Shortcut::Favorite)) {
            self.actions.push(Action::AddFavorite(folder.clone()));
        }
        if item(ui, t("複製頁籤"), "") {
            self.layout
                .push(LayoutCommand::Duplicate(path, folder.clone()));
        }
        if item(ui, t("向右分割窗格"), "") {
            self.layout
                .push(LayoutCommand::SplitRight(path, folder.clone()));
        }
        if item(ui, t("向下分割窗格"), "") {
            self.layout.push(LayoutCommand::SplitDown(path, folder));
        }
        if item(ui, t("放大／還原窗格"), t("雙擊")) {
            self.layout.push(LayoutCommand::ToggleZoom(path));
        }
        if item(ui, t("關閉頁籤"), &platform::hint(Shortcut::CloseTab)) {
            self.layout.push(LayoutCommand::Close(tab.id));
        }
    }
    fn on_add(&mut self, path: NodePath) {
        self.layout.push(LayoutCommand::Add(path));
    }

    fn allowed_in_windows(&self, _tab: &mut Tab) -> bool {
        false
    }

    fn scroll_bars(&self, _tab: &Tab) -> [bool; 2] {
        [false, false]
    }
}

/// 背景工作回報給介面的事件。
enum Event {
    /// 檔案操作結束：重讀所有頁籤（網路磁碟等監看不到變動）。
    Changed,
    /// 右鍵功能表選了「重新命名」。
    Rename(u64),
    /// 新資料夾建立完成。
    Created(u64, PathBuf),
}

/// 送出事件並喚醒介面。
fn notify(events: &Sender<Event>, ctx: &egui::Context, event: Event) {
    let _ = events.send(event);
    ctx.request_repaint();
}

/// 建立「新增資料夾」，名稱重複時加上編號。
fn create_folder(parent: &Path) -> std::io::Result<PathBuf> {
    for number in 1..1000 {
        let name = match number {
            1 => t("新增資料夾").to_owned(),
            n => format!("{} ({n})", t("新增資料夾")),
        };
        let path = parent.join(name);
        match std::fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

pub struct App {
    events: (Sender<Event>, Receiver<Event>),
    /// 剪貼簿裡「剪下」中的項目，清單上淡化顯示。
    cut: HashSet<PathBuf>,
    clipboard_seen: u32,
    dock: DockState<Tab>,
    /// 有窗格放大時，這裡保存完整版面與被放大的窗格，`dock` 只含該窗格。
    zoom: Option<(DockState<Tab>, NodePath)>,
    show_hidden: bool,
    window_size: [f32; 2],
    sidebar: Sidebar,
    show_sidebar: bool,
    sidebar_width: f32,
    icons: Icons,
    thumbs: Thumbs,
    preview: Preview,
    show_preview: bool,
    preview_width: f32,
    menu: ContextMenu,
    prefs: Prefs,
    /// 無法載入的自訂配色檔與語法檔，列在設定面板。
    problems: Vec<String>,
    settings_open: bool,
    settings_anchor: egui::Rect,
    saved: String,
    last_save: Instant,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, config: Config) -> Self {
        let mut prefs = config.prefs;
        let mut background = config.preview_colors;
        // 舊版把「與 FEditor 相同」記在底色設定裡
        if background == "feditor" {
            prefs.share_feditor = true;
            background.clear();
        }
        prefs.apply(&cc.egui_ctx);
        let problems = prefs.problems();
        platform::init(cc, &cc.egui_ctx);
        let mut dock = config
            .dock
            .filter(|d| d.iter_all_tabs().next().is_some())
            .unwrap_or_else(|| DockState::new(vec![Tab::new(home_dir())]));
        // 上次開啟的資料夾可能已經不存在或磁碟未接上，錯誤會顯示在頁籤內
        if let Some(path) = std::env::args_os().nth(1).map(PathBuf::from)
            && path.is_dir()
        {
            dock.push_to_focused_leaf(Tab::new(path));
        }
        // Markdown 預覽裡的圖片
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let preview = Preview::new(background, prefs.clone());
        Self {
            events: channel(),
            cut: HashSet::new(),
            clipboard_seen: 0,
            dock,
            zoom: None,
            show_hidden: config.show_hidden,
            window_size: config.window_size,
            sidebar: Sidebar::new(config.favorites),
            show_sidebar: config.show_sidebar,
            sidebar_width: config.sidebar_width,
            icons: Icons::default(),
            thumbs: Thumbs::default(),
            preview,
            show_preview: config.show_preview,
            preview_width: config.preview_width,
            menu: ContextMenu::new(),
            prefs,
            problems,
            settings_open: false,
            settings_anchor: egui::Rect::NOTHING,
            saved: String::new(),
            last_save: Instant::now(),
        }
    }

    /// 目前焦點窗格的作用中頁籤。
    fn focused_leaf(&self) -> Option<NodePath> {
        self.dock
            .focused_leaf()
            .filter(|&p| self.dock.leaf(p).is_ok())
            .or_else(|| self.dock.iter_leaves().next().map(|(p, _)| p))
    }

    fn active_tab(&mut self) -> Option<&mut Tab> {
        let path = self.focused_leaf()?;
        let leaf = self.dock.leaf_mut(path).ok()?;
        let active = leaf.active.0;
        leaf.tabs.get_mut(active)
    }

    fn add_tab(&mut self, leaf: NodePath, folder: PathBuf) {
        self.dock.set_focused_node_and_surface(leaf);
        self.dock.push_to_focused_leaf(Tab::new(folder));
    }

    fn apply_layout(&mut self, command: LayoutCommand) {
        match command {
            LayoutCommand::Add(leaf) => {
                let folder = self
                    .dock
                    .leaf(leaf)
                    .ok()
                    .and_then(|l| l.tabs.get(l.active.0))
                    .map_or_else(home_dir, |t| t.path.clone());
                self.add_tab(leaf, folder);
            }
            LayoutCommand::Duplicate(leaf, folder) => self.add_tab(leaf, folder),
            LayoutCommand::SplitRight(leaf, folder) => self.split(leaf, folder, true),
            LayoutCommand::SplitDown(leaf, folder) => self.split(leaf, folder, false),
            LayoutCommand::Close(id) => {
                let found = self
                    .dock
                    .iter_all_tabs()
                    .find(|(_, t)| t.id == id)
                    .map(|(path, _)| path);
                if let Some(path) = found {
                    self.dock.remove_tab(path);
                }
            }
            LayoutCommand::ToggleZoom(leaf) => {
                if self.zoom.is_some() {
                    self.unzoom();
                } else {
                    self.zoom(leaf);
                }
            }
        }
    }

    fn zoom(&mut self, leaf: NodePath) {
        if let Some(zoomed) = layout::zoom(&mut self.dock, leaf) {
            let full = std::mem::replace(&mut self.dock, zoomed);
            self.zoom = Some((full, leaf));
        }
    }

    /// 還原版面，回傳原本被放大的窗格。
    fn unzoom(&mut self) -> Option<NodePath> {
        let (full, leaf) = self.zoom.take()?;
        let zoomed = std::mem::replace(&mut self.dock, full);
        layout::unzoom(zoomed, &mut self.dock, leaf);
        Some(leaf)
    }

    fn split(&mut self, leaf: NodePath, folder: PathBuf, right: bool) {
        // 放大中要分割時先還原版面
        let leaf = self.unzoom().unwrap_or(leaf);
        let tabs = vec![Tab::new(folder)];
        let tree = self.dock.main_surface_mut();
        let node: NodeIndex = leaf.node;
        if right {
            tree.split_right(node, 0.5, tabs);
        } else {
            tree.split_below(node, 0.5, tabs);
        }
    }

    fn open(&mut self, path: &Path) {
        let folder = path
            .metadata()
            .is_ok_and(|meta| platform::is_folder(path, &meta));
        if folder {
            if let Some(tab) = self.active_tab() {
                tab.navigate(path.to_path_buf());
            }
        } else {
            platform::open(path);
        }
    }

    /// 在作用中的頁籤帶到 `path`：資料夾直接進去，檔案則到所在資料夾並選取。
    fn reveal(&mut self, path: &Path) {
        let Ok(meta) = path.metadata() else {
            return;
        };
        let folder = platform::is_folder(path, &meta);
        let Some(tab) = self.active_tab() else {
            return;
        };
        if folder {
            tab.navigate(path.to_path_buf());
        } else if let Some(parent) = path.parent() {
            // 重新組一次路徑，分隔符號才會和清單裡的一致
            let path: PathBuf = path.components().collect();
            tab.navigate(parent.components().collect());
            tab.selected = [path.clone()].into_iter().collect();
            tab.cursor = Some(path);
            tab.scroll_to_cursor = true;
        }
    }

    fn show_menu(&mut self, ctx: &egui::Context, id: u64, background: bool) {
        let Some((_, tab)) = self.dock.iter_all_tabs().find(|(_, t)| t.id == id) else {
            return;
        };
        let target = if background {
            MenuTarget::Background(tab.path.clone())
        } else {
            MenuTarget::Items(tab.selection())
        };
        let extended = ctx.input(|i| i.modifiers.shift);
        let (events, ctx) = (self.events.0.clone(), ctx.clone());
        self.menu.show(
            target,
            extended,
            Box::new(move |rename| {
                if rename {
                    notify(&events, &ctx, Event::Rename(id));
                }
                notify(&events, &ctx, Event::Changed);
            }),
        );
    }

    /// 檔案操作結束時呼叫的回呼。
    fn changed(&self, ctx: &egui::Context) -> Box<dyn FnOnce() + Send> {
        let (events, ctx) = (self.events.0.clone(), ctx.clone());
        Box::new(move || notify(&events, &ctx, Event::Changed))
    }

    fn tab_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.dock
            .iter_all_tabs_mut()
            .map(|(_, t)| t)
            .find(|t| t.id == id)
    }

    fn handle_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.events.1.try_recv() {
            match event {
                Event::Changed => {
                    self.sidebar.refresh();
                    for (_, tab) in self.dock.iter_all_tabs_mut() {
                        tab.dirty.store(true, Ordering::Relaxed);
                    }
                }
                Event::Rename(id) => {
                    if let Some(tab) = self.tab_mut(id) {
                        tab.start_rename();
                    }
                }
                Event::Created(id, path) => {
                    if let Some(tab) = self.tab_mut(id)
                        && path.parent() == Some(tab.path.as_path())
                    {
                        tab.pending = Some((path, true));
                        tab.dirty.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
        for drop in dnd::take_drops() {
            if drop.effect == Effect::Link {
                // 只有資料夾能加到最愛
                for path in drop.paths.into_iter().filter(|p| p.is_dir()) {
                    self.sidebar.add_favorite(path);
                }
                continue;
            }
            let done = self.changed(ctx);
            platform::transfer(drop.paths, drop.folder, drop.effect == Effect::Move, done);
        }
        let sequence = platform::clipboard_sequence();
        if sequence != self.clipboard_seen {
            self.clipboard_seen = sequence;
            self.cut = platform::clipboard_cut().into_iter().collect();
        }
    }

    fn new_folder(&mut self, ctx: &egui::Context) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let (id, parent) = (tab.id, tab.path.clone());
        let (events, ctx) = (self.events.0.clone(), ctx.clone());
        std::thread::spawn(move || match create_folder(&parent) {
            Ok(path) => notify(&events, &ctx, Event::Created(id, path)),
            Err(error) => eprintln!(
                "{}",
                fill("無法建立資料夾：{error}", &[("error", error.to_string())])
            ),
        });
    }

    fn paste(&mut self, ctx: &egui::Context) {
        let Some(folder) = self.active_tab().map(|t| t.path.clone()) else {
            return;
        };
        let Some((paths, cut)) = platform::clipboard_get() else {
            return;
        };
        // 剪下後貼回原處等於沒有動作
        if cut && paths.iter().all(|p| p.parent() == Some(folder.as_path())) {
            return;
        }
        platform::transfer(paths, folder, cut, self.changed(ctx));
        if cut {
            platform::clipboard_clear();
        }
    }

    /// 複製、剪下、貼上、刪除、重新命名、新資料夾。
    fn file_shortcuts(&mut self, ctx: &egui::Context, paste: bool) {
        let (copy, cut, shift) = ctx.input(|i| {
            (
                i.events.iter().any(|e| matches!(e, egui::Event::Copy)),
                i.events.iter().any(|e| matches!(e, egui::Event::Cut)),
                i.modifiers.shift && !i.modifiers.command,
            )
        });
        let pressed = |shortcut| platform::pressed(ctx, shortcut);
        if paste {
            self.paste(ctx);
        }
        if pressed(Shortcut::NewFolder) {
            self.new_folder(ctx);
        }
        // Windows 上 Shift+Delete 會以「剪下」事件送達，代表永久刪除
        let permanent = pressed(Shortcut::DeletePermanently) || (cut && shift);
        let delete = pressed(Shortcut::Delete) || permanent;
        let rename = pressed(Shortcut::Rename);
        let done = self.changed(ctx);
        let Some(tab) = self.active_tab() else {
            return;
        };
        if rename {
            tab.start_rename();
        }
        let selection = tab.selection();
        if selection.is_empty() {
            return;
        }
        if delete {
            platform::delete(selection, permanent, done);
        } else if copy || cut {
            platform::clipboard_set(&selection, cut);
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        // 一律取走，避免在輸入框裡貼上之後又貼一次檔案
        let paste = platform::take_paste_request();
        if self.settings_open && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.settings_open = false;
            return;
        }
        // 正在輸入文字時，按鍵交給輸入框
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        self.file_shortcuts(ctx, paste);
        let shortcut = |shortcut| platform::pressed(ctx, shortcut);
        let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
        if shortcut(Shortcut::ShowHidden) {
            self.show_hidden = !self.show_hidden;
        }
        if shortcut(Shortcut::Preview) {
            self.show_preview = !self.show_preview;
        }
        if shortcut(Shortcut::Sidebar) {
            self.show_sidebar = !self.show_sidebar;
        }
        if shortcut(Shortcut::Favorite)
            && let Some(folder) = self.active_tab().map(|t| t.path.clone())
        {
            self.sidebar.add_favorite(folder);
        }
        let Some(leaf) = self.focused_leaf() else {
            return;
        };
        let show_hidden = self.show_hidden;
        if shortcut(Shortcut::NewTab) {
            self.apply_layout(LayoutCommand::Add(leaf));
            return;
        }
        if shortcut(Shortcut::CloseTab) {
            if let Ok(l) = self.dock.leaf(leaf) {
                let tab = l.active;
                self.dock.remove_tab((leaf, tab).into());
            }
            return;
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        if shortcut(Shortcut::Back) {
            tab.go_back();
        } else if shortcut(Shortcut::Forward) {
            tab.go_forward();
        } else if shortcut(Shortcut::Up) {
            tab.go_up();
        } else if shortcut(Shortcut::Refresh) {
            tab.reload(ctx);
        } else if shortcut(Shortcut::EditPath) {
            tab.path_edit = Some(tab.path.display().to_string());
            tab.focus_path_edit = true;
        } else if shortcut(Shortcut::Details) {
            tab.view = View::Details;
            tab.scroll_to_cursor = true;
        } else if shortcut(Shortcut::Grid) {
            tab.view = View::Grid;
            tab.scroll_to_cursor = true;
        } else if shortcut(Shortcut::Large) {
            tab.view = View::Large;
            tab.scroll_to_cursor = true;
        } else if shortcut(Shortcut::Filter) {
            tab.open_filter();
        } else if shortcut(Shortcut::SelectAll) {
            tab.selected = tab
                .visible(show_hidden)
                .into_iter()
                .map(|i| tab.entries[i].path.clone())
                .collect();
        } else if pressed(Modifiers::NONE, Key::Escape) {
            // 第一次取消選取，再按一次取消篩選
            if tab.selected.is_empty() {
                tab.filter = None;
            } else {
                tab.selected.clear();
            }
        } else if pressed(Modifiers::SHIFT, Key::ArrowDown) {
            tab.move_cursor(&tab.visible(show_hidden), tab.row_step(), true);
        } else if pressed(Modifiers::SHIFT, Key::ArrowUp) {
            tab.move_cursor(&tab.visible(show_hidden), -tab.row_step(), true);
        } else if pressed(Modifiers::NONE, Key::ArrowDown) {
            tab.move_cursor(&tab.visible(show_hidden), tab.row_step(), false);
        } else if pressed(Modifiers::NONE, Key::ArrowUp) {
            tab.move_cursor(&tab.visible(show_hidden), -tab.row_step(), false);
        } else if tab.view != View::Details && pressed(Modifiers::SHIFT, Key::ArrowRight) {
            tab.move_cursor(&tab.visible(show_hidden), 1, true);
        } else if tab.view != View::Details && pressed(Modifiers::SHIFT, Key::ArrowLeft) {
            tab.move_cursor(&tab.visible(show_hidden), -1, true);
        } else if tab.view != View::Details && pressed(Modifiers::NONE, Key::ArrowRight) {
            tab.move_cursor(&tab.visible(show_hidden), 1, false);
        } else if tab.view != View::Details && pressed(Modifiers::NONE, Key::ArrowLeft) {
            tab.move_cursor(&tab.visible(show_hidden), -1, false);
        } else if shortcut(Shortcut::Open)
            && let [path] = tab.selection().as_slice()
        {
            let path = path.clone();
            self.open(&path);
        }
    }

    /// 主工具列（兼標題列）：左邊是窗格開關，右邊是設定與視窗按鈕。
    fn toolbar(&mut self, ui: &mut Ui) {
        let mut frame = egui::Frame::side_top_panel(ui.style());
        if chrome::CUSTOM {
            // 視窗按鈕要貼齊上緣與右緣
            frame.inner_margin.top = 0;
            frame.inner_margin.bottom = 0;
            frame.inner_margin.right = 0;
        } else if chrome::TRANSPARENT {
            frame.inner_margin.top = chrome::TRANSPARENT_MARGIN as i8;
            frame.inner_margin.bottom = chrome::TRANSPARENT_MARGIN as i8;
        }
        let margin = frame.inner_margin;
        egui::Panel::top("toolbar")
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = chrome::BUTTON_GAP;
                    ui.set_min_height(chrome::BAR_HEIGHT);
                    if chrome::EXTENDED {
                        let mut bar = egui::Rect::from_min_size(
                            ui.cursor().min,
                            egui::vec2(ui.available_width(), chrome::BAR_HEIGHT),
                        );
                        if chrome::TRANSPARENT {
                            // 連同邊緣的內縮都可以拖曳
                            bar += margin;
                        }
                        chrome::drag_area(ui, bar);
                    }
                    if chrome::TRANSPARENT {
                        ui.add_space(platform::title_bar_inset());
                    }
                    if chrome::CUSTOM {
                        chrome::app_icon(ui);
                    }
                    let hint = tip(t("顯示／隱藏資料夾樹"), Shortcut::Sidebar);
                    if chrome::button(ui, chrome::Icon::Tree, &hint, self.show_sidebar).clicked() {
                        self.show_sidebar = !self.show_sidebar;
                    }
                    let hint = tip(t("顯示／隱藏預覽窗格"), Shortcut::Preview);
                    if chrome::button(ui, chrome::Icon::Preview, &hint, self.show_preview).clicked()
                    {
                        self.show_preview = !self.show_preview;
                    }
                    let layout = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(layout, |ui| {
                        if chrome::CUSTOM {
                            chrome::caption_buttons(ui);
                            chrome::separator(ui);
                        }
                        let mut hint = t("設定（語言、外觀、配色）").to_owned();
                        if !self.problems.is_empty() {
                            hint = format!("{hint}\n{}", t("有自訂的配色檔或語法檔無法載入"));
                        }
                        let more =
                            chrome::button(ui, chrome::Icon::More, &hint, self.settings_open);
                        if !self.problems.is_empty() {
                            chrome::badge(ui, more.rect);
                        }
                        if more.clicked() {
                            self.settings_open = !self.settings_open;
                            if self.settings_open {
                                // 配色檔可能剛改過
                                self.apply_prefs(ui.ctx());
                            }
                        }
                        self.settings_anchor = more.rect;
                    });
                });
            });
    }

    /// 套用設定，並重讀自訂的配色檔與語法檔。
    fn apply_prefs(&mut self, ctx: &egui::Context) {
        self.prefs.apply(ctx);
        self.preview.set_prefs(self.prefs.clone());
        self.problems = self.prefs.problems();
    }

    /// 設定面板；有變更就立刻套用。
    fn settings_area(&mut self, ctx: &egui::Context) {
        if !self.settings_open {
            return;
        }
        // 面板開著時切到編輯器修改檔案，回來就更新
        let focused = |e: &egui::Event| matches!(e, egui::Event::WindowFocused(true));
        if ctx.input(|i| i.events.iter().any(focused)) {
            self.apply_prefs(ctx);
        }
        let mut prefs = self.prefs.clone();
        self.settings_open = settings::show(ctx, self.settings_anchor, &mut prefs, &self.problems);
        if prefs != self.prefs {
            self.prefs = prefs;
            self.apply_prefs(ctx);
            ctx.request_repaint();
        }
    }

    fn sidebar_panel(&mut self, ui: &mut Ui, actions: &mut Vec<Action>, zones: &mut Vec<Zone>) {
        if !self.show_sidebar {
            return;
        }
        let frame = side_frame(ui, egui::Margin { right: 0, ..MARGIN });
        let current = self.active_tab().map(|t| t.path.clone());
        let panel = egui::Panel::left("sidebar")
            .default_size(self.sidebar_width)
            .size_range(150.0..=400.0)
            .resizable(true)
            .show_separator_line(false)
            .frame(frame)
            .show(ui, |ui| {
                self.sidebar.show(
                    ui,
                    current.as_deref(),
                    self.show_hidden,
                    &mut self.icons,
                    actions,
                    zones,
                )
            });
        self.sidebar_width = panel.response.rect.width();
    }

    fn preview_panel(&mut self, ui: &mut Ui) {
        if !self.show_preview {
            return;
        }
        let frame = side_frame(ui, egui::Margin { left: 0, ..MARGIN });
        let tab = self.focused_leaf().and_then(|p| {
            let leaf = self.dock.leaf(p).ok()?;
            leaf.tabs.get(leaf.active.0)
        });
        let panel = egui::Panel::right("preview")
            .default_size(self.preview_width)
            .size_range(200.0..=700.0)
            .resizable(true)
            .show_separator_line(false)
            .frame(frame)
            .show(ui, |ui| {
                let close = self.preview.show(ui, tab);
                // 佔滿寬度，內容較窄時窗格才不會縮回去
                ui.allocate_space(egui::vec2(ui.available_width(), 0.0));
                close
            });
        self.preview_width = panel.response.rect.width();
        if let Some(path) = self.preview.take_link() {
            self.reveal(&path);
        }
        if panel.inner {
            self.show_preview = false;
        }
    }

    fn save(&mut self) {
        // 保存的永遠是完整版面
        let zoomed = self.unzoom();
        // 借用版面序列化，完成後放回
        let dock = std::mem::replace(&mut self.dock, DockState::new(Vec::new()));
        let config = Config {
            window_size: self.window_size,
            show_hidden: self.show_hidden,
            show_sidebar: self.show_sidebar,
            sidebar_width: self.sidebar_width,
            favorites: Some(self.sidebar.favorites.clone()),
            dock: Some(dock),
            show_preview: self.show_preview,
            preview_width: self.preview_width,
            preview_colors: self.preview.colors.clone(),
            prefs: self.prefs.clone(),
        };
        if let Some(text) = config.serialize()
            && text != self.saved
        {
            Config::write(&text);
            self.saved = text;
        }
        if let Some(dock) = config.dock {
            self.dock = dock;
        }
        if let Some(leaf) = zoomed {
            self.zoom(leaf);
        }
        self.last_save = Instant::now();
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // 啟動時介面縮放一律是 1，保存的大小要換算回未縮放的點
        let zoom = ctx.zoom_factor();
        ctx.input(|i| {
            let viewport = i.viewport();
            if viewport.maximized != Some(true)
                && viewport.minimized != Some(true)
                && let Some(rect) = viewport.inner_rect
            {
                self.window_size = [rect.width() * zoom, rect.height() * zoom];
            }
        });
        self.thumbs.begin_frame(&ctx);
        self.handle_events(&ctx);
        self.shortcuts(&ctx);

        // 剛載入版面時沒有焦點窗格，指定一個，作用中標示才看得到
        if self.dock.focused_leaf().is_none()
            && let Some(leaf) = self.focused_leaf()
        {
            self.dock.set_focused_node_and_surface(leaf);
        }

        platform::apply_window_icon();
        let mut actions = Vec::new();
        let mut sidebar_zones = Vec::new();
        self.toolbar(ui);
        // 根 `Ui` 沒有底色，側邊欄與預覽窗格外框周圍的留白也要鋪滿主題背景
        ui.painter().rect_filled(
            ui.available_rect_before_wrap(),
            egui::CornerRadius::ZERO,
            ui.visuals().panel_fill,
        );
        self.sidebar_panel(ui, &mut actions, &mut sidebar_zones);
        self.preview_panel(ui);
        let mut viewer = Viewer {
            show_hidden: self.show_hidden,
            cut: &self.cut,
            zoomed: self.zoom.is_some(),
            double_clicked: None,
            zones: sidebar_zones,
            icons: &mut self.icons,
            thumbs: &mut self.thumbs,
            actions: &mut actions,
            layout: Vec::new(),
            crosses: Vec::new(),
        };
        let mut style = egui_dock::Style::from_egui(ui.style());
        style.tab_bar.height = 30.0;
        // 拖曳頁籤時直接標示放下後會佔的區域，不顯示方向按鈕
        let accent = ui.visuals().hyperlink_color;
        style.overlay.overlay_type = egui_dock::OverlayType::HighlightedAreas;
        style.overlay.selection_color = accent.gamma_multiply(0.22);
        style.overlay.hovered_leaf_highlight.stroke = egui::Stroke::new(1.5, accent);
        style.overlay.hovered_leaf_highlight.corner_radius = egui::CornerRadius::same(5);
        // 窗格間距與側邊欄旁的留白一致
        let panel_fill = ui.visuals().panel_fill;
        style.separator.width = GAP;
        style.separator.color_idle = panel_fill;
        style.separator.color_hovered = accent.gamma_multiply(0.45);
        style.separator.color_dragged = accent;
        style.main_surface_border_stroke = egui::Stroke::NONE;
        // 作用中窗格的頁籤用強調色底
        let active = ui.visuals().selection.bg_fill;
        for tab in [
            &mut style.tab.focused,
            &mut style.tab.focused_with_kb_focus,
            &mut style.tab.active_with_kb_focus,
        ] {
            tab.bg_fill = active;
            tab.text_color = ui.visuals().strong_text_color();
        }
        // 清單所在的內容區用配色的編輯區底色
        let body = ui.visuals().extreme_bg_color;
        style.tab.tab_body.bg_fill = body;
        style.tab.active.bg_fill = body;
        style.tab.active_with_kb_focus.bg_fill = body;
        // 放大中只有一個窗格，不允許再分割
        let splits = if self.zoom.is_some() {
            egui_dock::AllowedSplits::None
        } else {
            egui_dock::AllowedSplits::All
        };
        // 版面切換與讀檔會產生新的 `DockState`，內建文字每次都要設定
        self.dock.translations.accessibility.add_button = tip(t("新增頁籤"), Shortcut::NewTab);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(ui.visuals().panel_fill)
                    .inner_margin(GAP as i8),
            )
            .show(ui, |ui| {
                DockArea::new(&mut self.dock)
                    .style(style)
                    .show_add_buttons(true)
                    .show_leaf_close_all_buttons(false)
                    .show_leaf_collapse_buttons(false)
                    .show_close_buttons(false)
                    .allowed_splits(splits)
                    .show_inside(ui, &mut viewer);
                for &(rect, hovered) in &viewer.crosses {
                    paint_cross(ui, rect, hovered);
                    // 頁籤本身是可拖曳的手形，按鈕上改成可以點的游標
                    if hovered && ctx.dragged_id().is_none() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                }
                // 有多個窗格時框出作用中的那一個
                if self.dock.iter_leaves().nth(1).is_some()
                    && let Some(leaf) = self.dock.focused_leaf()
                    && let Ok(leaf) = self.dock.leaf(leaf)
                {
                    ui.painter().rect_stroke(
                        leaf.rect,
                        egui::CornerRadius::same(5),
                        egui::Stroke::new(1.5, accent),
                        egui::StrokeKind::Outside,
                    );
                }
            });
        dnd::set_zones(viewer.zones);
        if let Some(rect) = dnd::highlight() {
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop"));
            ctx.layer_painter(layer).rect_stroke(
                rect.shrink(1.0),
                egui::CornerRadius::same(5),
                egui::Stroke::new(2.0, ui.visuals().hyperlink_color),
                egui::StrokeKind::Inside,
            );
        }
        let mut commands = viewer.layout;
        if let Some(id) = viewer.double_clicked
            && let Some((path, _)) = self.dock.iter_all_tabs().find(|(_, t)| t.id == id)
        {
            commands.push(LayoutCommand::ToggleZoom(path.node_path()));
        }
        for command in commands {
            self.apply_layout(command);
        }
        for action in actions {
            match action {
                Action::Open(path) => self.open(&path),
                // 不先檢查是否存在，沒有回應的網路磁碟才不會卡住介面
                Action::Navigate(path) => {
                    if let Some(tab) = self.active_tab() {
                        tab.navigate(path);
                    }
                }
                Action::AddFavorite(path) => self.sidebar.add_favorite(path),
                Action::TogglePreview => self.show_preview = !self.show_preview,
                Action::SystemMenu(path) => {
                    let (events, ctx) = (self.events.0.clone(), ctx.clone());
                    self.menu.show(
                        MenuTarget::Items(vec![path]),
                        false,
                        Box::new(move |_| notify(&events, &ctx, Event::Changed)),
                    );
                }
                Action::StartDrag(id) => {
                    if let Some(tab) = self.tab_mut(id) {
                        platform::start_drag(tab.selection());
                    }
                }
                Action::OpenInNewTab(path) => {
                    if let Some(leaf) = self.focused_leaf() {
                        self.add_tab(leaf, path);
                    }
                }
                Action::Menu { tab, background } => self.show_menu(&ctx, tab, background),
                Action::Rename { tab, path, name } => {
                    let done = self.changed(&ctx);
                    if let Some(tab) = self.tab_mut(tab) {
                        tab.pending = Some((path.with_file_name(&name), false));
                    }
                    platform::rename(path, name, done);
                }
            }
        }
        self.settings_area(&ctx);
        // 放大中的窗格頁籤全關掉時，還原版面並移除該窗格
        if self.zoom.is_some() && self.dock.iter_all_tabs().next().is_none() {
            self.unzoom();
            ctx.request_repaint();
        }
        // 關掉最後一個頁籤時回到家目錄，視窗不會變成一片空白
        if self.dock.iter_all_tabs().next().is_none() {
            self.dock = DockState::new(vec![Tab::new(home_dir())]);
            ctx.request_repaint();
        }
        if self.last_save.elapsed() >= AUTOSAVE_INTERVAL {
            self.save();
        }
        // 閒置時 egui 不會重繪，排定下一次自動保存
        ctx.request_repaint_after(AUTOSAVE_INTERVAL);
    }

    fn on_exit(&mut self) {
        self.save();
    }
}
