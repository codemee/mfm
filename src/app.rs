//! 主程式：窗格版面（`egui_dock`）、快捷鍵與動作處理。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, Modifiers, Ui};
use egui_dock::{DockArea, DockState, NodeIndex, NodePath, TabViewer};

use crate::chrome;
use crate::config::{Shared, Store, Window};
use crate::dnd::{self, Effect, Zone};
use crate::i18n::{fill, t};
use crate::layout;
use crate::platform::{self, ContextMenu, MenuTarget, Shortcut, tip};
use crate::preview::Preview;
use crate::session::{Session, Start};
use crate::settings::{self, Prefs};
use crate::sidebar::Sidebar;
use crate::tab::{Tab, TabColor, View};
use crate::theme;
use crate::thumbs::Thumbs;
use crate::views::{self, Action, Icons};

const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(5);
const STATUS_HEIGHT: f32 = 20.0;
/// 窗格至少這麼寬，狀態列才顯示磁碟的剩餘空間。
const SPACE_MIN_WIDTH: f32 = 320.0;
/// 窗格之間與視窗內緣的間距。
const GAP: f32 = 6.0;
const MARGIN: egui::Margin = egui::Margin::same(GAP as i8);

fn home_dir() -> PathBuf {
    directories::UserDirs::new()
        .map(|d| d.home_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 只顯示這個標色的頁籤；`None` 指沒有標色的頁籤。
type ColorFilter = Option<TabColor>;

/// 版面調整指令：在 `DockArea` 繪製中無法改版面，先排入佇列。
enum LayoutCommand {
    Add(NodePath),
    Duplicate(NodePath, PathBuf, Option<TabColor>),
    SplitRight(NodePath, PathBuf, Option<TabColor>),
    SplitDown(NodePath, PathBuf, Option<TabColor>),
    ToggleZoom(NodePath),
    /// 依標色篩選頁籤；`None` 表示全部顯示。
    Filter(Option<ColorFilter>),
    Close(u64),
}

struct Viewer<'a> {
    show_hidden: bool,
    cut: &'a HashSet<PathBuf>,
    zoomed: bool,
    color_filter: Option<ColorFilter>,
    /// 頁籤標題的字型。
    font: egui::FontId,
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
    /// 各頁籤的位置，拖曳檔案停在上面時切換過去。
    tabs: Vec<(egui::Rect, u64)>,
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
        let title = format!("{}      ", tab.title());
        let Some(color) = tab.color else {
            return title.into();
        };
        let format = |color| egui::TextFormat::simple(self.font.clone(), color);
        let mut job = egui::text::LayoutJob::default();
        job.append("● ", 0.0, format(color.rgb()));
        // 其餘文字沿用頁籤樣式的顏色
        job.append(&title, 0.0, format(egui::Color32::PLACEHOLDER));
        job.into()
    }

    fn ui(&mut self, ui: &mut Ui, tab: &mut Tab) {
        tab.poll(ui.ctx(), self.show_hidden);
        // 整個頁籤內容代表目前資料夾；之後加入的路徑列與資料夾列蓋在上面
        let whole = self.zones.len();
        self.zones
            .push(Zone::folder(ui.clip_rect(), tab.path.clone()));
        views::pathbar::show(ui, tab, self.show_hidden, &mut self.zones, self.actions);
        // 路徑列可能剛換了資料夾
        self.zones[whole].folder = tab.path.clone();
        ui.separator();
        // 路徑列可能剛換了資料夾
        tab.poll(ui.ctx(), self.show_hidden);
        if tab.is_search() {
            // 搜尋結果來自各個子資料夾，拖一小段就放開時不能搬到目前資料夾
            self.zones[whole].rect = egui::Rect::NOTHING;
        }
        if tab.is_trash() && tab.error.is_none() {
            views::trash::bar(ui, tab, self.actions);
            ui.separator();
        }
        if let Some(error) = &tab.error {
            ui.colored_label(
                ui.visuals().error_fg_color,
                fill("無法開啟：{error}", &[("error", error.to_string())]),
            );
            if tab.is_trash() {
                views::trash::error_help(ui);
            }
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
                if let Some(space) = tab.space
                    && status.width() >= SPACE_MIN_WIDTH
                {
                    let text = egui::RichText::new(views::details::format_space(space)).weak();
                    let galley = egui::WidgetText::from(text).into_galley(
                        ui,
                        Some(egui::TextWrapMode::Extend),
                        f32::INFINITY,
                        egui::TextStyle::Body,
                    );
                    let size = galley.size();
                    let pos = egui::pos2(
                        status.right() - size.x - 4.0,
                        status.center().y - size.y / 2.0,
                    );
                    let color = ui.visuals().weak_text_color();
                    ui.painter().galley(pos, galley, color);
                    // 左邊的文字不能蓋到剩餘空間
                    ui.set_max_width((status.width() - size.x - 16.0).max(0.0));
                }
                let search = tab.search_status();
                let searching = search.as_ref().is_some_and(|s| s.running);
                if searching || (tab.is_loading() && tab.entries.is_empty()) {
                    ui.spinner();
                }
                let shown = tab.visible(self.show_hidden).len();
                let mut text = if let Some(search) = search {
                    let count = [("count", shown.to_string())];
                    let mut text = if search.running {
                        fill("搜尋中，已找到 {count} 個項目", &count)
                    } else {
                        fill("找到 {count} 個項目（含子資料夾）", &count)
                    };
                    if search.truncated {
                        let limit = crate::search::LIMIT.to_string();
                        text += &fill("　只列出前 {limit} 個", &[("limit", limit)]);
                    }
                    if search.unreadable > 0 {
                        let count = search.unreadable.to_string();
                        text += &fill("　{count} 個資料夾無法讀取", &[("count", count)]);
                    }
                    text
                } else if tab.filter.as_ref().is_some_and(|f| !f.trim().is_empty()) {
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
        self.tabs.push((response.rect, tab.id));
        let cross = close_rect(response.rect);
        let on_cross = |pos: Option<egui::Pos2>| pos.is_some_and(|p| cross.contains(p));
        let closing = response.clicked() && on_cross(response.interact_pointer_pos());
        if closing || response.middle_clicked() {
            self.layout.push(LayoutCommand::Close(tab.id));
        } else if response.double_clicked() {
            self.double_clicked = Some(tab.id);
        }
        self.crosses.push((cross, on_cross(response.hover_pos())));
        // `egui_dock` 滑過就用手形，改成真的在拖移時才換游標
        let dragging = response.ctx.input(|i| i.pointer.is_decidedly_dragging());
        if response.hovered() && !dragging {
            response.ctx.set_cursor_icon(egui::CursorIcon::Default);
        }
    }

    fn context_menu(&mut self, ui: &mut Ui, tab: &mut Tab, path: NodePath) {
        let folder = tab.path.clone();
        ui.weak(t("頁籤標色"));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for color in TabColor::ALL {
                let on = tab.color == Some(color);
                if chrome::color_dot(ui, Some(color.rgb()), color.label(), on).clicked() {
                    tab.color = Some(color);
                    ui.close();
                }
            }
            if tab.color.is_some()
                && theme::small_icon_button(ui, theme::Icon::Close, t("無標色")).clicked()
            {
                tab.color = None;
                ui.close();
            }
        });
        let color = tab.color;
        let item = |ui: &mut Ui, label: &str, shortcut: &str| {
            let button = egui::Button::new(label).shortcut_text(shortcut);
            let clicked = ui.add(button).clicked();
            if clicked {
                ui.close();
            }
            clicked
        };
        if self.color_filter.is_some() {
            if item(ui, t("顯示所有頁籤"), "") {
                self.layout.push(LayoutCommand::Filter(None));
            }
        } else if color.is_some() && item(ui, t("只顯示這個顏色的頁籤"), "") {
            self.layout.push(LayoutCommand::Filter(Some(color)));
        }
        ui.separator();
        if item(ui, t("加到最愛"), &platform::hint(Shortcut::Favorite)) {
            self.actions.push(Action::AddFavorite(folder.clone()));
        }
        if item(ui, t("複製頁籤"), "") {
            self.layout
                .push(LayoutCommand::Duplicate(path, folder.clone(), color));
        }
        if item(ui, t("向右分割窗格"), "") {
            self.layout
                .push(LayoutCommand::SplitRight(path, folder.clone(), color));
        }
        if item(ui, t("向下分割窗格"), "") {
            self.layout
                .push(LayoutCommand::SplitDown(path, folder, color));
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

/// 依標色篩選時使用：版面裡只有頁籤編號，內容轉交給 [`Viewer`]。
struct FilteredViewer<'a, 'b> {
    inner: &'a mut Viewer<'b>,
    tabs: HashMap<u64, &'a mut Tab>,
    /// 畫面上的窗格對應到完整版面的窗格。
    leaves: HashMap<NodePath, NodePath>,
}

impl TabViewer for FilteredViewer<'_, '_> {
    type Tab = u64;

    fn id(&mut self, id: &mut u64) -> egui::Id {
        egui::Id::unique(("tab", *id))
    }

    fn title(&mut self, id: &mut u64) -> egui::WidgetText {
        match self.tabs.get_mut(id) {
            Some(tab) => self.inner.title(tab),
            None => "".into(),
        }
    }

    fn ui(&mut self, ui: &mut Ui, id: &mut u64) {
        if let Some(tab) = self.tabs.get_mut(id) {
            self.inner.ui(ui, tab);
        }
    }

    fn on_tab_button(&mut self, id: &mut u64, response: &egui::Response) {
        if let Some(tab) = self.tabs.get_mut(id) {
            self.inner.on_tab_button(tab, response);
        }
    }

    fn context_menu(&mut self, ui: &mut Ui, id: &mut u64, path: NodePath) {
        if let (Some(tab), Some(&home)) = (self.tabs.get_mut(id), self.leaves.get(&path)) {
            self.inner.context_menu(ui, tab, home);
        }
    }

    fn on_add(&mut self, path: NodePath) {
        if let Some(&home) = self.leaves.get(&path) {
            self.inner.on_add(home);
        }
    }

    fn allowed_in_windows(&self, _id: &mut u64) -> bool {
        false
    }

    fn scroll_bars(&self, _id: &u64) -> [bool; 2] {
        [false, false]
    }
}

fn dock_area<T>(
    dock: &mut DockState<T>,
    style: egui_dock::Style,
    splits: egui_dock::AllowedSplits,
) -> DockArea<'_, T> {
    DockArea::new(dock)
        .style(style)
        .show_add_buttons(true)
        .show_leaf_close_all_buttons(false)
        .show_leaf_collapse_buttons(false)
        .show_close_buttons(false)
        .allowed_splits(splits)
}

/// 畫出窗格與頁籤，篩選中只畫符合標色的；回傳作用中窗格的範圍。
fn show_dock(
    ui: &mut Ui,
    dock: &mut DockState<Tab>,
    viewer: &mut Viewer,
    style: egui_dock::Style,
    splits: egui_dock::AllowedSplits,
) -> Option<egui::Rect> {
    let Some(color) = viewer.color_filter else {
        dock_area(dock, style, splits).show_inside(ui, viewer);
        return focused_rect(dock);
    };
    let mut view = layout::filtered(dock, color);
    let leaves = layout::leaf_map(&view, dock);
    let tabs = dock.iter_all_tabs_mut().map(|(_, t)| (t.id, t)).collect();
    let mut filtered = FilteredViewer {
        inner: viewer,
        tabs,
        leaves,
    };
    // 只看得到部分頁籤，搬移的位置對應不回完整版面，所以不能拖曳頁籤
    dock_area(&mut view, style, splits)
        .draggable_tabs(false)
        .show_inside(ui, &mut filtered);
    layout::write_back(&mut view, dock);
    focused_rect(&view)
}

/// 作用中窗格的範圍；只有一個窗格時不需要標示。
fn focused_rect<T>(dock: &DockState<T>) -> Option<egui::Rect> {
    dock.iter_leaves().nth(1)?;
    Some(dock.leaf(dock.focused_leaf()?).ok()?.rect)
}

/// 背景工作回報給介面的事件。
enum Event {
    /// 檔案操作結束：重讀所有頁籤（網路磁碟等監看不到變動）。
    Changed,
    /// 右鍵功能表選了「重新命名」。
    Rename(u64),
    /// 新資料夾建立完成。
    Created(u64, PathBuf),
    /// 退出磁碟的結果：跟著消失的磁碟，或失敗的原因。
    Ejected(PathBuf, Result<Vec<PathBuf>, String>),
}

/// 送出事件並喚醒介面。
fn notify(events: &Sender<Event>, ctx: &egui::Context, event: Event) {
    let _ = events.send(event);
    ctx.request_repaint();
}

/// 還原或刪除資源回收筒裡的項目。
fn run_trash(command: views::trash::Command, done: Box<dyn FnOnce() + Send>) {
    use views::trash::Command;
    match command {
        Command::Restore(items) => platform::restore(items, done),
        Command::Purge(items) => platform::purge(items, done),
        Command::Empty => platform::empty_trash(done),
    }
}

pub struct App {
    events: (Sender<Event>, Receiver<Event>),
    /// 剪貼簿裡「剪下」中的項目，清單上淡化顯示。
    cut: HashSet<PathBuf>,
    clipboard_seen: u32,
    dock: DockState<Tab>,
    /// 有窗格放大時，這裡保存完整版面與被放大的窗格，`dock` 只含該窗格。
    zoom: Option<(DockState<Tab>, NodePath)>,
    /// 依標色篩選頁籤；不保存，重新開啟時一律全部顯示。
    color_filter: Option<ColorFilter>,
    tab_hover: dnd::TabHover,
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
    /// 所有視窗共用的設定檔。
    store: Store,
    /// 這個視窗自己的版面檔。
    session: Session,
    last_save: Instant,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, start: Start, folder: Option<PathBuf>) -> Self {
        let Start {
            session,
            window: config,
            mut store,
        } = start;
        store.watch(&cc.egui_ctx);
        let Shared {
            favorites,
            mut prefs,
        } = store.current().clone();
        prefs.apply(&cc.egui_ctx);
        prefs.app_menu = platform::in_app_menu();
        prefs.folder_default = platform::opens_folders();
        let mut problems = prefs.problems();
        // 執行檔可能搬了位置
        if prefs.app_menu == Some(true) {
            problems.extend(platform::set_app_menu(true).err());
        }
        problems.extend(platform::update_folder_handler().err());
        platform::init(cc, &cc.egui_ctx);
        let mut dock = config
            .dock
            .filter(|d| d.iter_all_tabs().next().is_some())
            .unwrap_or_else(|| DockState::new(vec![Tab::new(home_dir())]));
        // 上次開啟的資料夾可能已經不存在或磁碟未接上，錯誤會顯示在頁籤內
        if let Some(path) = folder {
            dock.push_to_focused_leaf(Tab::new(path));
        }
        // Markdown 預覽裡的圖片
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let preview = Preview::new(config.preview_colors, prefs.clone());
        Self {
            events: channel(),
            cut: HashSet::new(),
            clipboard_seen: 0,
            dock,
            zoom: None,
            color_filter: None,
            tab_hover: dnd::TabHover::default(),
            show_hidden: config.show_hidden,
            window_size: config.window_size,
            sidebar: Sidebar::new(
                favorites.unwrap_or_default(),
                config.quick_open,
                config.favorites_open,
            ),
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
            store,
            session,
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

    /// 篩選中新增的頁籤沒有指定標色時，跟著篩選的顏色，才看得到它。
    fn new_tab(&self, folder: PathBuf, color: Option<TabColor>) -> Tab {
        let mut tab = Tab::new(folder);
        tab.color = color.or(self.color_filter.flatten());
        tab
    }

    fn add_tab(&mut self, leaf: NodePath, folder: PathBuf, color: Option<TabColor>) {
        let tab = self.new_tab(folder, color);
        self.dock.set_focused_node_and_surface(leaf);
        self.dock.push_to_focused_leaf(tab);
    }

    /// 開啟系統或其他 mfm 交過來的資料夾；檔案則開啟所在的資料夾並選取。
    fn open_received(&mut self, paths: Vec<PathBuf>) {
        for (folder, files) in by_folder(paths) {
            let Some(leaf) = self.focused_leaf() else {
                return;
            };
            self.add_tab(leaf, folder, None);
            if let (Some(tab), Some(first)) = (self.active_tab(), files.first()) {
                tab.select_only(first.clone());
                tab.selected.extend(files);
            }
        }
    }

    fn set_color_filter(&mut self, color: Option<ColorFilter>) {
        // 同色的頁籤可能在其他窗格，先還原放大的窗格
        self.unzoom();
        self.color_filter = color;
    }

    /// 篩選中確保焦點在看得到的頁籤；沒有符合的頁籤，或已經沒有任何標色時取消篩選。
    fn check_color_filter(&mut self) {
        let Some(color) = self.color_filter else {
            return;
        };
        if self.filter_choices().is_empty() {
            self.color_filter = None;
            return;
        }
        if layout::focus_color(&mut self.dock, color) {
            return;
        }
        let restored = self.unzoom().is_some();
        if !restored || !layout::focus_color(&mut self.dock, color) {
            self.color_filter = None;
        }
    }

    /// 可以選的篩選：沒有標色，以及使用中的各個標色。完全沒有標色時不需要篩選。
    fn filter_choices(&self) -> Vec<ColorFilter> {
        let hidden = self.zoom.iter().flat_map(|(full, _)| full.iter_all_tabs());
        let used: Vec<Option<TabColor>> = self
            .dock
            .iter_all_tabs()
            .chain(hidden)
            .map(|(_, tab)| tab.color)
            .collect();
        if used.iter().all(Option::is_none) {
            return Vec::new();
        }
        std::iter::once(None)
            .chain(TabColor::ALL.map(Some))
            .filter(|c| used.contains(c))
            .collect()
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
                self.add_tab(leaf, folder, None);
            }
            LayoutCommand::Duplicate(leaf, folder, color) => self.add_tab(leaf, folder, color),
            LayoutCommand::SplitRight(leaf, folder, color) => {
                self.split(leaf, folder, color, true);
            }
            LayoutCommand::SplitDown(leaf, folder, color) => {
                self.split(leaf, folder, color, false);
            }
            LayoutCommand::Filter(color) => self.set_color_filter(color),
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

    fn split(&mut self, leaf: NodePath, folder: PathBuf, color: Option<TabColor>, right: bool) {
        // 放大中要分割時先還原版面
        let leaf = self.unzoom().unwrap_or(leaf);
        let tabs = vec![self.new_tab(folder, color)];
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
        } else {
            // 重新組一次路徑，分隔符號才會和清單裡的一致
            tab.locate(path.components().collect());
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
                        tab.mark_changed();
                    }
                }
                Event::Ejected(drive, result) => self.ejected(&drive, result),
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
            if platform::is_trash(&drop.folder) {
                platform::delete(drop.paths, false, done);
                continue;
            }
            platform::transfer(drop.paths, drop.folder, drop.effect == Effect::Move, done);
        }
        let sequence = platform::clipboard_sequence();
        if sequence != self.clipboard_seen {
            self.clipboard_seen = sequence;
            self.cut = platform::clipboard_cut().into_iter().collect();
        }
    }

    fn eject(&mut self, ctx: &egui::Context, drive: PathBuf) {
        if !self.sidebar.start_eject(&drive) {
            return;
        }
        let (events, ctx) = (self.events.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let result = platform::eject(&drive);
            notify(&events, &ctx, Event::Ejected(drive, result));
        });
    }

    fn ejected(&mut self, drive: &Path, result: Result<Vec<PathBuf>, String>) {
        let name = self.sidebar.drive_name(drive);
        match result {
            Ok(gone) => {
                self.sidebar.end_eject(drive, &gone);
                let hidden = self.zoom.iter_mut();
                let tabs = hidden
                    .flat_map(|(full, _)| full.iter_all_tabs_mut())
                    .chain(self.dock.iter_all_tabs_mut());
                for (_, tab) in tabs {
                    if gone.iter().any(|d| tab.path.starts_with(d)) {
                        tab.navigate(home_dir());
                    } else if tab.is_trash() {
                        // 裡面可能有那個磁碟上的項目
                        tab.mark_changed();
                    }
                }
            }
            Err(reason) => {
                self.sidebar.end_eject(drive, &[]);
                platform::message(fill("無法退出「{name}」", &[("name", name)]), reason);
            }
        }
    }

    fn new_folder(&mut self, ctx: &egui::Context) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        if tab.is_trash() {
            return;
        }
        let (id, parent) = (tab.id, tab.path.clone());
        let (events, ctx) = (self.events.0.clone(), ctx.clone());
        std::thread::spawn(move || match platform::create_folder(&parent) {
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
        if platform::is_trash(&folder) {
            return;
        }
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

    /// 複製、剪下、貼上、刪除、重新命名、新資料夾、復原。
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
        if pressed(Shortcut::Undo) {
            platform::undo(self.changed(ctx));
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
        if tab.is_trash() {
            // 裡面的項目還原之後才能使用，只能刪除
            if delete {
                let command = views::trash::purge(tab);
                run_trash(command, done);
            }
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
        if platform::dialog_open() {
            return;
        }
        if self.settings_open && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.settings_open = false;
            return;
        }
        // 正在輸入文字時，按鍵交給輸入框
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let typed = platform::typed(ctx);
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
        // 選單開著，或正要重新命名時，打的字不是要找項目
        if !typed.is_empty() && tab.renaming.is_none() && !egui::Popup::is_any_open(ctx) {
            tab.type_ahead(&tab.visible(show_hidden), &typed, Instant::now());
        }
        if shortcut(Shortcut::Back) {
            tab.go_back();
        } else if shortcut(Shortcut::Forward) {
            tab.go_forward();
        } else if shortcut(Shortcut::Up) {
            tab.go_up();
        } else if shortcut(Shortcut::Refresh) {
            tab.reload(ctx);
        } else if shortcut(Shortcut::EditPath) {
            tab.edit_path();
        } else if shortcut(Shortcut::Details) {
            tab.view = View::Details;
            tab.scroll_to_cursor = true;
        } else if shortcut(Shortcut::Grid) {
            tab.view = View::Grid;
            tab.scroll_to_cursor = true;
        } else if shortcut(Shortcut::Large) {
            tab.view = View::Large;
            tab.scroll_to_cursor = true;
        } else if shortcut(Shortcut::Search) {
            // 其他平台比對時不管多按的 Shift，要排在「篩選」前面
            tab.open_filter(true);
        } else if shortcut(Shortcut::Filter) {
            tab.open_filter(false);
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
        } else if shortcut(Shortcut::Locate) {
            if let [path] = tab.selection().as_slice()
                && !tab.is_trash()
            {
                tab.locate(path.clone());
            }
        } else if !tab.is_trash()
            && shortcut(Shortcut::Open)
            && let [path] = tab.selection().as_slice()
        {
            let path = path.clone();
            self.open(&path);
        }
    }

    /// 主工具列（兼標題列）：左邊是窗格開關，右邊是設定與視窗按鈕。
    fn toolbar(&mut self, ui: &mut Ui) {
        let mut frame = egui::Frame::side_top_panel(ui.style()).fill(egui::Color32::TRANSPARENT);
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
                        chrome::caption_buttons(ui, chrome::Side::Left);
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
                    self.color_dots(ui);
                    let layout = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(layout, |ui| {
                        if chrome::CUSTOM {
                            chrome::caption_buttons(ui, chrome::Side::Right);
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
                                // 其他視窗可能改了桌面整合的設定
                                self.prefs.app_menu = platform::in_app_menu();
                                self.prefs.folder_default = platform::opens_folders();
                                // 配色檔可能剛改過
                                self.apply_prefs(ui.ctx());
                            }
                        }
                        self.settings_anchor = more.rect;
                    });
                });
            });
    }

    /// 點一下只顯示該色（空心圓點為沒有標色）的頁籤，再點一下全部顯示。
    fn color_dots(&mut self, ui: &mut Ui) {
        let colors = self.filter_choices();
        if colors.is_empty() {
            return;
        }
        chrome::separator(ui);
        for color in colors {
            let on = self.color_filter == Some(color);
            let hint = match color {
                _ if on => t("顯示所有頁籤").to_owned(),
                Some(color) => fill(
                    "只顯示{color}頁籤",
                    &[("color", color.label().to_lowercase())],
                ),
                None => t("只顯示沒有標色的頁籤").to_owned(),
            };
            if chrome::color_dot(ui, color.map(TabColor::rgb), &hint, on).clicked() {
                self.set_color_filter((!on).then_some(color));
            }
        }
        if self.color_filter.is_some()
            && theme::small_icon_button(ui, theme::Icon::Close, t("顯示所有頁籤")).clicked()
        {
            self.set_color_filter(None);
        }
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
            let mut failed = None;
            if prefs.app_menu != self.prefs.app_menu {
                failed = platform::set_app_menu(prefs.app_menu == Some(true)).err();
            }
            if prefs.folder_default != self.prefs.folder_default {
                failed = platform::set_opens_folders(prefs.folder_default == Some(true)).err();
            }
            // 兩項會互相影響，都以系統的狀態為準
            prefs.app_menu = platform::in_app_menu();
            prefs.folder_default = platform::opens_folders();
            self.prefs = prefs;
            self.apply_prefs(ctx);
            self.problems.extend(failed);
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

    /// 和其他視窗同步最愛與偏好設定。
    fn sync_shared(&mut self, ctx: &egui::Context, poll: bool) {
        let mine = Shared {
            favorites: Some(self.sidebar.favorites.clone()),
            prefs: self.prefs.clone().with_system_state(&Prefs::default()),
        };
        let Some(new) = self.store.sync(&mine, poll) else {
            return;
        };
        self.sidebar.favorites = new.favorites.unwrap_or_default();
        if new.prefs != mine.prefs {
            self.prefs = new.prefs.with_system_state(&self.prefs);
            self.apply_prefs(ctx);
        }
        ctx.request_repaint();
    }

    /// 保存這個視窗的版面；`closing` 表示視窗正要關閉。
    fn save(&mut self, closing: bool) {
        // 保存的永遠是完整版面
        let zoomed = self.unzoom();
        // 借用版面序列化，完成後放回
        let dock = std::mem::replace(&mut self.dock, DockState::new(Vec::new()));
        let config = Window {
            window_size: self.window_size,
            show_hidden: self.show_hidden,
            show_sidebar: self.show_sidebar,
            sidebar_width: self.sidebar_width,
            quick_open: self.sidebar.quick_open,
            favorites_open: self.sidebar.favorites_open,
            dock: Some(dock),
            show_preview: self.show_preview,
            preview_width: self.preview_width,
            preview_colors: self.preview.colors.clone(),
        };
        if closing {
            self.session.close(&config);
        } else {
            self.session.save(&config);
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
    /// 圓角外面要完全透明。
    #[cfg(target_os = "linux")]
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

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
        self.check_color_filter();
        let received = platform::take_folders(&ctx);
        self.open_received(received);
        self.shortcuts(&ctx);

        // 剛載入版面時沒有焦點窗格，指定一個，作用中標示才看得到
        if self.dock.focused_leaf().is_none()
            && let Some(leaf) = self.focused_leaf()
        {
            self.dock.set_focused_node_and_surface(leaf);
        }

        platform::apply_window_icon();
        // 各區塊都不另外鋪底色，才不會蓋掉視窗的圓角
        chrome::window_background(ui);
        let mut actions = Vec::new();
        let mut sidebar_zones = Vec::new();
        self.toolbar(ui);
        // 快捷鍵可能關掉頁籤，工具列可能換了篩選
        self.check_color_filter();
        self.sidebar_panel(ui, &mut actions, &mut sidebar_zones);
        self.preview_panel(ui);
        let mut viewer = Viewer {
            show_hidden: self.show_hidden,
            cut: &self.cut,
            zoomed: self.zoom.is_some(),
            color_filter: self.color_filter,
            font: egui::TextStyle::Button.resolve(ui.style()),
            double_clicked: None,
            zones: sidebar_zones,
            icons: &mut self.icons,
            thumbs: &mut self.thumbs,
            actions: &mut actions,
            layout: Vec::new(),
            crosses: Vec::new(),
            tabs: Vec::new(),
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
        // 沒選到的頁籤文字淡一些，才看得出每個窗格目前是哪一個
        let weak = ui.visuals().weak_text_color();
        style.tab.inactive.text_color = weak;
        style.tab.inactive_with_kb_focus.text_color = weak;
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
            .frame(egui::Frame::new().inner_margin(GAP as i8))
            .show(ui, |ui| {
                let focused = show_dock(ui, &mut self.dock, &mut viewer, style, splits);
                for &(rect, hovered) in &viewer.crosses {
                    paint_cross(ui, rect, hovered);
                    // 頁籤本身是一般游標，按鈕上改成可以點的游標
                    if hovered && ctx.dragged_id().is_none() {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                }
                // 有多個窗格時框出作用中的那一個
                if let Some(rect) = focused {
                    ui.painter().rect_stroke(
                        rect,
                        egui::CornerRadius::same(5),
                        egui::Stroke::new(1.5, accent),
                        egui::StrokeKind::Outside,
                    );
                }
            });
        let hovered = dnd::pointer().and_then(|pos| {
            let tab = viewer.tabs.iter().find(|(rect, _)| rect.contains(pos))?;
            Some(tab.1)
        });
        if let Some(id) = self.tab_hover.update(hovered, Instant::now())
            && layout::activate(&mut self.dock, id)
        {
            ctx.request_repaint();
        }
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
                Action::Locate(path) => {
                    if let Some(tab) = self.active_tab() {
                        tab.locate(path);
                    }
                }
                Action::AddFavorite(path) => self.sidebar.add_favorite(path),
                Action::Eject(drive) => self.eject(&ctx, drive),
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
                        self.add_tab(leaf, path, None);
                    }
                }
                Action::Trash(command) => run_trash(command, self.changed(&ctx)),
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
        chrome::resize_edges(&ctx);
        platform::show_dialogs(&ctx);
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
        let due = self.last_save.elapsed() >= AUTOSAVE_INTERVAL;
        self.sync_shared(&ctx, due);
        if due {
            self.save(false);
        }
        // 閒置時 egui 不會重繪，排定下一次自動保存
        ctx.request_repaint_after(AUTOSAVE_INTERVAL);
    }

    fn on_exit(&mut self) {
        self.save(true);
        platform::shutdown();
    }
}

/// 要開啟的資料夾，以及各自要選取的檔案；同一個資料夾的檔案放在一起。
fn by_folder(paths: Vec<PathBuf>) -> Vec<(PathBuf, Vec<PathBuf>)> {
    let mut groups: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for path in paths {
        let meta = path.metadata();
        let is_folder = meta.is_ok_and(|meta| platform::is_folder(&path, &meta));
        let Some(parent) = path.parent().filter(|_| !is_folder) else {
            groups.push((path, Vec::new()));
            continue;
        };
        let mut same = groups.iter_mut();
        match same.find(|(folder, files)| folder == parent && !files.is_empty()) {
            Some((_, files)) => files.push(path),
            None => groups.push((parent.to_path_buf(), vec![path])),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, PointerButton, Pos2, RawInput, Rect, vec2};

    use super::*;

    struct Harness {
        ctx: egui::Context,
        dock: DockState<Tab>,
        icons: Icons,
        thumbs: Thumbs,
        filter: Option<ColorFilter>,
        cursor: egui::CursorIcon,
    }

    impl Harness {
        fn new(dock: DockState<Tab>, filter: Option<ColorFilter>) -> Self {
            let ctx = egui::Context::default();
            Prefs::default().apply(&ctx);
            Self {
                ctx,
                dock,
                icons: Icons::default(),
                thumbs: Thumbs::default(),
                filter,
                cursor: egui::CursorIcon::Default,
            }
        }

        /// 畫一幀，回傳畫出來的文字與排入的版面指令。
        fn frame(&mut self, events: Vec<Event>) -> (Vec<(String, Rect)>, Vec<LayoutCommand>) {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut commands = Vec::new();
            let cut = HashSet::new();
            let mut output = self.ctx.run_ui(input, |ui| {
                let mut viewer = Viewer {
                    show_hidden: false,
                    cut: &cut,
                    zoomed: false,
                    color_filter: self.filter,
                    font: egui::TextStyle::Button.resolve(ui.style()),
                    double_clicked: None,
                    zones: Vec::new(),
                    icons: &mut self.icons,
                    thumbs: &mut self.thumbs,
                    actions: &mut actions,
                    layout: Vec::new(),
                    crosses: Vec::new(),
                    tabs: Vec::new(),
                };
                let style = egui_dock::Style::from_egui(ui.style());
                let splits = egui_dock::AllowedSplits::None;
                show_dock(ui, &mut self.dock, &mut viewer, style, splits);
                commands.append(&mut viewer.layout);
            });
            output.textures_delta.clear();
            self.cursor = output.platform_output.cursor_icon;
            let texts = output.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => {
                    Some((t.galley.text().trim().to_owned(), t.visual_bounding_rect()))
                }
                _ => None,
            });
            (texts.collect(), commands)
        }

        fn click(&mut self, pos: Pos2) -> Vec<LayoutCommand> {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(pos), button(true)]);
            self.frame(vec![button(false)]).1
        }
    }

    #[test]
    fn received_files_are_grouped_by_folder() {
        let root = std::path::absolute(".").unwrap();
        let (src, main, app) = (
            root.join("src"),
            root.join("src/main.rs"),
            root.join("src/app.rs"),
        );
        let readme = root.join("README.md");
        let paths = vec![src.clone(), main.clone(), readme.clone(), app.clone()];
        let expected = [
            (src.clone(), Vec::new()),
            (src, vec![main, app]),
            (root, vec![readme]),
        ];
        assert_eq!(by_folder(paths), expected);
    }

    #[test]
    fn cursor_changes_only_while_dragging_a_tab() {
        let tabs = ["one", "two"].map(|name| Tab::new(Path::new("no-such-folder").join(name)));
        let mut h = Harness::new(DockState::new(tabs.into()), None);
        h.frame(Vec::new());
        let (texts, _) = h.frame(Vec::new());
        let pos = texts.iter().find(|(t, _)| t == "one").unwrap().1.center();
        h.frame(vec![Event::PointerMoved(pos)]);
        h.frame(Vec::new());
        assert_eq!(h.cursor, egui::CursorIcon::Default);
        h.frame(vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        assert_eq!(h.cursor, egui::CursorIcon::Default, "只按住還不算拖移");
        for step in 1..=3 {
            let moved = pos + vec2(15.0 * step as f32, 0.0);
            h.frame(vec![Event::PointerMoved(moved)]);
        }
        assert_eq!(h.cursor, egui::CursorIcon::Grabbing);
    }

    #[test]
    fn filtered_tabs_are_drawn_and_clickable() {
        let tab = |name: &str, color| {
            let mut tab = Tab::new(Path::new("no-such-folder").join(name));
            tab.color = color;
            tab
        };
        let red = Some(TabColor::Red);
        let mut dock = DockState::new(vec![tab("plain", None)]);
        let tree = dock.main_surface_mut();
        let tabs = vec![tab("other", None), tab("one", red), tab("two", red)];
        let [_, right] = tree.split_right(NodeIndex::root(), 0.5, tabs);
        tree.split_below(right, 0.5, vec![tab("three", red)]);
        assert!(layout::focus_color(&mut dock, Some(TabColor::Red)));
        let mut h = Harness::new(dock, Some(red));

        h.frame(Vec::new());
        let (texts, _) = h.frame(Vec::new());
        let titles: Vec<_> = texts.iter().filter(|(t, _)| t.starts_with('●')).collect();
        let names: Vec<_> = titles.iter().map(|(t, _)| t.as_str()).collect();
        assert_eq!(names, ["● one", "● two", "● three"]);
        assert!(!texts.iter().any(|(t, _)| t == "plain" || t == "other"));
        let two = titles[1].1.center();

        // 點篩選後的第二個頁籤，切換到完整版面裡對應的那一個
        h.click(two);
        let home = h.dock.focused_leaf().unwrap();
        let leaf = h.dock.leaf(home).unwrap();
        assert_eq!(leaf.tabs.len(), 3);
        assert_eq!(leaf.tabs[leaf.active.0].title(), "two");

        // 新增按鈕作用在完整版面的同一個窗格（按鈕在頁籤列的右端）
        let commands = h.click(egui::pos2(1000.0 - 12.0, two.y));
        assert!(
            matches!(commands.as_slice(), [LayoutCommand::Add(path)] if *path == home),
            "{} 個指令",
            commands.len()
        );
    }
}
