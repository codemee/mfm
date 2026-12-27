//! 側邊欄：最愛與資料夾樹（以磁碟為根）。系統查詢與列目錄一律在背景執行。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, CornerRadius, Pos2, Rect, Sense, Stroke, TextStyle, TextureHandle, Ui, pos2, vec2,
};

use crate::dnd::Zone;
use crate::fs::{self, Folder};
use crate::i18n::t;
use crate::platform::{self, Shortcut};
use crate::views::{self, Action, Icons};

const ROW_HEIGHT: f32 = 24.0;
const HEADER_HEIGHT: f32 = 22.0;
const INDENT: f32 = 14.0;
/// 磁碟清單與展開中的資料夾多久重讀一次。
const REFRESH: Duration = Duration::from_secs(5);
const QUICK_REFRESH: Duration = Duration::from_secs(15);

type Rgba = (usize, usize, Vec<u8>);
type Info = (PathBuf, Option<(String, Option<Rgba>)>);

/// 資源回收筒裡有沒有東西，以及對應的圖示。
type Trash = (bool, Option<Rgba>);

/// 系統顯示名稱與圖示。
#[derive(Default)]
struct Place {
    name: Option<String>,
    icon: Option<TextureHandle>,
}

#[derive(Default)]
struct Node {
    children: Option<Vec<Folder>>,
    loading: Option<Receiver<Vec<Folder>>>,
    loaded_at: Option<Instant>,
}

/// 側邊欄裡的一列。
struct Row<'a> {
    path: &'a Path,
    name: &'a str,
    icon: Option<TextureHandle>,
    depth: usize,
    /// `None` 表示沒有展開箭頭。
    expanded: Option<bool>,
    faded: bool,
}

#[derive(Default)]
struct Response {
    toggle: bool,
    action: Option<Action>,
}

pub struct Sidebar {
    pub favorites: Vec<PathBuf>,
    /// 「快速存取」與「最愛」是否展開。
    pub quick_open: bool,
    pub favorites_open: bool,
    drives: Vec<PathBuf>,
    drives_loading: Option<Receiver<Vec<PathBuf>>>,
    drives_loaded_at: Option<Instant>,
    places: HashMap<PathBuf, Place>,
    infos: Vec<Receiver<Info>>,
    /// 查詢中的路徑。
    querying: HashSet<PathBuf>,
    /// 檔案總管「快速存取」的資料夾。
    quick: Vec<PathBuf>,
    quick_loading: Option<Receiver<Vec<PathBuf>>>,
    quick_loaded_at: Option<Instant>,
    expanded: HashSet<PathBuf>,
    nodes: HashMap<PathBuf, Node>,
    trash_full: bool,
    trash_icon: Option<TextureHandle>,
    trash_loading: Option<Receiver<Trash>>,
    trash_loaded_at: Option<Instant>,
}

/// 第一次使用時的最愛：系統的常用資料夾。
pub fn default_favorites() -> Vec<PathBuf> {
    let Some(dirs) = directories::UserDirs::new() else {
        return Vec::new();
    };
    [
        Some(dirs.home_dir()),
        dirs.desktop_dir(),
        dirs.download_dir(),
        dirs.document_dir(),
        dirs.picture_dir(),
        dirs.audio_dir(),
        dirs.video_dir(),
    ]
    .into_iter()
    .flatten()
    .map(Path::to_path_buf)
    .collect()
}

fn fallback_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

impl Sidebar {
    pub fn new(favorites: Vec<PathBuf>, quick_open: bool, favorites_open: bool) -> Self {
        Self {
            favorites,
            quick_open,
            favorites_open,
            drives: Vec::new(),
            drives_loading: None,
            drives_loaded_at: None,
            places: HashMap::new(),
            infos: Vec::new(),
            querying: HashSet::new(),
            quick: Vec::new(),
            quick_loading: None,
            quick_loaded_at: None,
            expanded: HashSet::new(),
            nodes: HashMap::new(),
            trash_full: false,
            trash_icon: None,
            trash_loading: None,
            trash_loaded_at: None,
        }
    }

    pub fn add_favorite(&mut self, path: PathBuf) {
        // 側邊欄一直看得到資源回收筒
        if platform::is_trash(&path) {
            return;
        }
        // 收合時也要看得到加入的結果
        self.favorites_open = true;
        if !self.favorites.contains(&path) {
            self.favorites.push(path);
        }
    }

    /// 檔案操作之後呼叫：下次繪製時重讀展開中的資料夾。
    pub fn refresh(&mut self) {
        self.quick_loaded_at = None;
        self.trash_loaded_at = None;
        for node in self.nodes.values_mut() {
            node.loaded_at = None;
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.drives_loading
            && let Ok(drives) = rx.try_recv()
        {
            // 磁碟標籤可能改了（換隨身碟等），重新查詢
            for drive in &drives {
                self.request_info(ctx, drive.clone());
            }
            self.drives = drives;
            self.drives_loading = None;
        }
        if self.drives_loading.is_none()
            && self.drives_loaded_at.is_none_or(|t| t.elapsed() >= REFRESH)
        {
            let (tx, rx) = channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(platform::drives());
                ctx.request_repaint();
            });
            self.drives_loading = Some(rx);
            self.drives_loaded_at = Some(Instant::now());
        }
        if let Some(rx) = &self.quick_loading
            && let Ok(quick) = rx.try_recv()
        {
            self.quick = quick;
            self.quick_loading = None;
        }
        if self.quick_loading.is_none()
            && self
                .quick_loaded_at
                .is_none_or(|t| t.elapsed() >= QUICK_REFRESH)
        {
            let (tx, rx) = channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(platform::quick_access());
                ctx.request_repaint();
            });
            self.quick_loading = Some(rx);
            self.quick_loaded_at = Some(Instant::now());
        }
        if let Some(rx) = &self.trash_loading
            && let Ok((full, icon)) = rx.try_recv()
        {
            self.trash_full = full;
            self.trash_icon = icon.and_then(|i| views::texture(ctx, i));
            self.trash_loading = None;
        }
        if self.trash_loading.is_none()
            && self
                .trash_loaded_at
                .is_none_or(|t| t.elapsed() >= QUICK_REFRESH)
        {
            let (tx, rx) = channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || {
                let full = platform::trash_has_items();
                let _ = tx.send((full, platform::trash_icon(full)));
                ctx.request_repaint();
            });
            self.trash_loading = Some(rx);
            self.trash_loaded_at = Some(Instant::now());
        }
        let missing: Vec<PathBuf> = self
            .favorites
            .iter()
            .chain(&self.quick)
            .filter(|p| !self.places.contains_key(*p))
            .cloned()
            .collect();
        for path in missing {
            self.places.insert(path.clone(), Place::default());
            self.request_info(ctx, path);
        }
        let places = &mut self.places;
        let querying = &mut self.querying;
        self.infos.retain(|rx| match rx.try_recv() {
            Ok((path, info)) => {
                querying.remove(&path);
                if let Some((name, icon)) = info {
                    let place = places.entry(path).or_default();
                    place.name = Some(name);
                    place.icon = icon.and_then(|i| views::texture(ctx, i));
                }
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        });
    }

    /// 每個路徑一條執行緒：沒有回應的網路磁碟不會拖住其他項目。
    fn request_info(&mut self, ctx: &egui::Context, path: PathBuf) {
        if !self.querying.insert(path.clone()) {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let info = platform::shell_info(&path);
            let _ = tx.send((path, info));
            ctx.request_repaint();
        });
        self.infos.push(rx);
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        current: Option<&Path>,
        show_hidden: bool,
        icons: &mut Icons,
        actions: &mut Vec<Action>,
        zones: &mut Vec<Zone>,
    ) {
        self.poll(ui.ctx());
        // 資源回收筒固定在最下面，展開很多資料夾時也看得到
        let height = ui.available_height() - ROW_HEIGHT - 2.0 * ui.spacing().item_spacing.y;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .max_height(height.max(0.0))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                section_header(ui, t("快速存取"), &mut self.quick_open);
                if self.quick_open {
                    self.quick_rows(ui, current, icons, actions, zones);
                }
                ui.add_space(8.0);
                // 標題、清單下方的提示列都可以放資料夾進來；清單中的列仍然是搬移目標
                let title = section_header(ui, t("最愛"), &mut self.favorites_open);
                zones.push(Zone::favorites(title.rect.intersect(ui.clip_rect())));
                if self.favorites_open {
                    self.favorite_rows(ui, current, icons, actions, zones);
                    let hint = ui.add_sized(
                        vec2(ui.available_width(), ROW_HEIGHT),
                        egui::Label::new(
                            egui::RichText::new(t("＋ 拖曳資料夾到此加入"))
                                .weak()
                                .small(),
                        )
                        .truncate(),
                    );
                    zones.push(Zone::favorites(hint.rect.intersect(ui.clip_rect())));
                }
                ui.add_space(8.0);
                ui.weak(t("本機"));
                for drive in self.drives.clone() {
                    let place = self.places.get(&drive);
                    let name = place
                        .and_then(|p| p.name.clone())
                        .unwrap_or_else(|| drive.display().to_string());
                    let icon = place
                        .and_then(|p| p.icon.clone())
                        .or_else(|| icons.folder(ui.ctx()));
                    self.tree(
                        ui,
                        (&drive, &name, icon, false),
                        0,
                        current,
                        show_hidden,
                        icons,
                        actions,
                        zones,
                    );
                }
            });
        self.trash_row(ui, current, icons, actions, zones);
    }

    fn trash_row(
        &mut self,
        ui: &mut Ui,
        current: Option<&Path>,
        icons: &mut Icons,
        actions: &mut Vec<Action>,
        zones: &mut Vec<Zone>,
    ) {
        let row = Row {
            path: platform::trash_path(),
            name: platform::trash_name(),
            icon: self.trash_icon.clone().or_else(|| icons.folder(ui.ctx())),
            depth: 0,
            expanded: None,
            faded: false,
        };
        let mut empty = None;
        let out = show_row(ui, "trash", row, current, zones, |ui| {
            empty = views::trash::empty_item(ui, self.trash_full);
        });
        actions.extend(out.action);
        actions.extend(empty);
    }

    fn quick_rows(
        &mut self,
        ui: &mut Ui,
        current: Option<&Path>,
        icons: &mut Icons,
        actions: &mut Vec<Action>,
        zones: &mut Vec<Zone>,
    ) {
        for path in &self.quick {
            let place = self.places.get(path);
            let name = place
                .and_then(|p| p.name.clone())
                .unwrap_or_else(|| fallback_name(path));
            let icon = place
                .and_then(|p| p.icon.clone())
                .or_else(|| icons.folder(ui.ctx()));
            let row = Row {
                path,
                name: &name,
                icon,
                depth: 0,
                expanded: None,
                faded: false,
            };
            let mut extra = None;
            let out = show_row(ui, "quick", row, current, zones, |ui| {
                if ui
                    .add(
                        egui::Button::new(t("加到最愛"))
                            .shortcut_text(platform::hint(Shortcut::Favorite)),
                    )
                    .clicked()
                {
                    extra = Some(Action::AddFavorite(path.clone()));
                    ui.close();
                }
                // 釘選、取消釘選等由系統的功能表提供
                if ui.button(t("系統功能表…")).clicked() {
                    extra = Some(Action::SystemMenu(path.clone()));
                    ui.close();
                }
            });
            actions.extend(out.action);
            actions.extend(extra);
        }
    }

    fn favorite_rows(
        &mut self,
        ui: &mut Ui,
        current: Option<&Path>,
        icons: &mut Icons,
        actions: &mut Vec<Action>,
        zones: &mut Vec<Zone>,
    ) {
        enum Edit {
            Remove(usize),
            Swap(usize, usize),
        }
        let mut edit = None;
        let count = self.favorites.len();
        for (i, path) in self.favorites.iter().enumerate() {
            let place = self.places.get(path);
            let name = place
                .and_then(|p| p.name.clone())
                .unwrap_or_else(|| fallback_name(path));
            let icon = place
                .and_then(|p| p.icon.clone())
                .or_else(|| icons.folder(ui.ctx()));
            let row = Row {
                path,
                name: &name,
                icon,
                depth: 0,
                expanded: None,
                faded: false,
            };
            let out = show_row(ui, "favorite", row, current, zones, |ui| {
                if i > 0 && ui.button(t("上移")).clicked() {
                    edit = Some(Edit::Swap(i, i - 1));
                    ui.close();
                }
                if i + 1 < count && ui.button(t("下移")).clicked() {
                    edit = Some(Edit::Swap(i, i + 1));
                    ui.close();
                }
                if ui.button(t("從最愛移除")).clicked() {
                    edit = Some(Edit::Remove(i));
                    ui.close();
                }
            });
            actions.extend(out.action);
        }
        match edit {
            Some(Edit::Remove(i)) => {
                self.favorites.remove(i);
            }
            Some(Edit::Swap(a, b)) => self.favorites.swap(a, b),
            None => {}
        }
    }

    /// 畫出一個資料夾節點，展開時遞迴畫子資料夾。
    #[allow(clippy::too_many_arguments)]
    fn tree(
        &mut self,
        ui: &mut Ui,
        (path, name, icon, faded): (&Path, &str, Option<TextureHandle>, bool),
        depth: usize,
        current: Option<&Path>,
        show_hidden: bool,
        icons: &mut Icons,
        actions: &mut Vec<Action>,
        zones: &mut Vec<Zone>,
    ) {
        let expanded = self.expanded.contains(path);
        // 讀過而且沒有子資料夾的節點不顯示箭頭
        let childless = self
            .nodes
            .get(path)
            .and_then(|n| n.children.as_ref())
            .is_some_and(|c| c.iter().all(|f| f.hidden && !show_hidden));
        let row = Row {
            path,
            name,
            icon,
            depth,
            expanded: (!childless).then_some(expanded),
            faded,
        };
        let mut add_favorite = false;
        let out = show_row(ui, "tree", row, current, zones, |ui| {
            if ui
                .add(
                    egui::Button::new(t("加到最愛"))
                        .shortcut_text(platform::hint(Shortcut::Favorite)),
                )
                .clicked()
            {
                add_favorite = true;
                ui.close();
            }
        });
        if add_favorite {
            actions.push(Action::AddFavorite(path.to_path_buf()));
        }
        actions.extend(out.action);
        if out.toggle && !self.expanded.remove(path) {
            self.expanded.insert(path.to_path_buf());
            // 重新展開時讀最新內容
            if let Some(node) = self.nodes.get_mut(path) {
                node.loaded_at = None;
            }
        }
        if !self.expanded.contains(path) {
            return;
        }
        let ctx = ui.ctx().clone();
        let node = self.nodes.entry(path.to_path_buf()).or_default();
        if let Some(rx) = &node.loading
            && let Ok(children) = rx.try_recv()
        {
            node.children = Some(children);
            node.loading = None;
        }
        if node.loading.is_none() && node.loaded_at.is_none_or(|t| t.elapsed() >= REFRESH) {
            node.loading = Some(fs::load_folders(path.to_path_buf(), ctx));
            node.loaded_at = Some(Instant::now());
        }
        // 暫時取出，遞迴時才能借用整個側邊欄
        let Some(children) = node.children.take() else {
            return;
        };
        for child in children.iter().filter(|c| show_hidden || !c.hidden) {
            let icon = icons.folder(ui.ctx());
            self.tree(
                ui,
                (&child.path, &child.name, icon, child.hidden),
                depth + 1,
                current,
                show_hidden,
                icons,
                actions,
                zones,
            );
        }
        if let Some(node) = self.nodes.get_mut(path) {
            node.children = Some(children);
        }
    }
}

/// 可收合區塊的標題，點一下展開或收合。
fn section_header(ui: &mut Ui, title: &str, open: &mut bool) -> egui::Response {
    let size = vec2(ui.available_width(), HEADER_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *open = !*open;
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), *open, title)
    });
    if ui.is_rect_visible(rect) {
        let hovered = response.hovered() || response.has_focus();
        let visuals = ui.visuals();
        if hovered {
            let fill = visuals.widgets.hovered.weak_bg_fill;
            ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
        }
        let color = if hovered {
            visuals.text_color()
        } else {
            visuals.weak_text_color()
        };
        let text = ui.painter().text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            title,
            TextStyle::Body.resolve(ui.style()),
            color,
        );
        arrow(ui, pos2(text.max.x + 12.0, rect.center().y), *open);
    }
    response.on_hover_text(if *open { t("收合") } else { t("展開") })
}

fn arrow(ui: &Ui, center: Pos2, expanded: bool) {
    let points = if expanded {
        [vec2(-4.0, -2.0), vec2(0.0, 2.0), vec2(4.0, -2.0)]
    } else {
        [vec2(-2.0, -4.0), vec2(2.0, 0.0), vec2(-2.0, 4.0)]
    };
    ui.painter().add(egui::Shape::line(
        points.map(|p| center + p).to_vec(),
        Stroke::new(1.2, ui.visuals().weak_text_color()),
    ));
}

fn show_row(
    ui: &mut Ui,
    section: &str,
    row: Row,
    current: Option<&Path>,
    zones: &mut Vec<Zone>,
    menu: impl FnOnce(&mut Ui),
) -> Response {
    let mut out = Response::default();
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::hover());
    let id = ui.scope_id().with((section, row.path));
    let response = ui.interact(rect, id, Sense::click());
    let arrow_rect = Rect::from_min_size(
        pos2(rect.min.x + row.depth as f32 * INDENT, rect.min.y),
        vec2(16.0, ROW_HEIGHT),
    );
    // 後註冊的區域在上面，點箭頭不會同時切換資料夾
    let arrow_response = row
        .expanded
        .map(|_| ui.interact(arrow_rect, id.with("arrow"), Sense::click()));

    let visible = rect.intersect(ui.clip_rect());
    if visible.is_positive() {
        zones.push(Zone::folder(visible, row.path.to_path_buf()));
    }

    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let fill = if current == Some(row.path) {
            Some(visuals.selection.bg_fill)
        } else if response.hovered() || arrow_response.as_ref().is_some_and(|r| r.hovered()) {
            Some(visuals.widgets.hovered.weak_bg_fill)
        } else {
            None
        };
        if let Some(fill) = fill {
            ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
        }
        if let Some(expanded) = row.expanded {
            arrow(ui, arrow_rect.center(), expanded);
        }
        let mut x = arrow_rect.max.x + 2.0;
        let tint = egui::Color32::WHITE.gamma_multiply(if row.faded { 0.45 } else { 1.0 });
        if let Some(icon) = &row.icon {
            let place = Rect::from_min_size(pos2(x, rect.center().y - 8.0), vec2(16.0, 16.0));
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(icon.id(), place, uv, tint);
        }
        x += 22.0;
        let color = if row.faded {
            ui.visuals().weak_text_color()
        } else {
            ui.visuals().text_color()
        };
        let galley = egui::WidgetText::from(row.name).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            (rect.max.x - x - 4.0).max(0.0),
            TextStyle::Body,
        );
        let y = rect.center().y - galley.size().y / 2.0;
        ui.painter().galley(pos2(x, y), galley, color);
    }

    let new_tab =
        response.middle_clicked() || (response.clicked() && ui.input(|i| i.modifiers.command));
    if arrow_response.is_some_and(|r| r.clicked()) {
        out.toggle = true;
    } else if new_tab {
        out.action = Some(Action::OpenInNewTab(row.path.to_path_buf()));
    } else if response.double_clicked() && row.expanded.is_some() {
        out.toggle = true;
    } else if response.clicked() {
        out.action = Some(Action::Navigate(row.path.to_path_buf()));
    }
    let path = row.path.to_path_buf();
    response
        .on_hover_text(if platform::is_trash(&path) {
            row.name.to_owned()
        } else {
            path.display().to_string()
        })
        .context_menu(|ui| {
            if ui
                .add(egui::Button::new(t("在新頁籤開啟")).shortcut_text(format!(
                    "{}{}",
                    platform::COMMAND_PREFIX,
                    t("點擊")
                )))
                .clicked()
            {
                out.action = Some(Action::OpenInNewTab(path.clone()));
                ui.close();
            }
            menu(ui);
        });
    out
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, Modifiers, PointerButton, RawInput};

    use super::*;

    #[test]
    fn clicking_a_header_collapses_the_section() {
        let ctx = egui::Context::default();
        let mut open = true;
        let pos = pos2(20.0, 20.0);
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        for (events, expected) in [
            (vec![], true),
            (vec![Event::PointerMoved(pos), button(true)], true),
            (vec![button(false)], false),
            (vec![button(true)], false),
            (vec![button(false)], true),
        ] {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                ui.add_space(10.0);
                section_header(ui, "最愛", &mut open);
            });
            output.textures_delta.clear();
            assert_eq!(open, expected);
        }
    }

    #[test]
    fn adding_a_favorite_expands_the_section() {
        let mut sidebar = Sidebar::new(Vec::new(), true, false);
        sidebar.add_favorite("a".into());
        assert!(sidebar.favorites_open);
    }
}
