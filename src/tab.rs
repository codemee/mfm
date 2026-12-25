//! 單一頁籤的狀態：目前路徑、前後歷史、排序與選取。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use eframe::egui;
use notify::RecommendedWatcher;
use serde::{Deserialize, Serialize};

use crate::fs::{self, Entry, Listing, SortKey};
use crate::i18n::t;
use crate::views::marquee::Marquee;

/// 連續的檔案變動（例如複製大量檔案）最多每隔這麼久重讀一次。
const RELOAD_INTERVAL: Duration = Duration::from_millis(400);

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// 清單內正在重新命名的項目。
pub struct Rename {
    pub path: PathBuf,
    pub text: String,
    /// 第一次繪製時取得焦點並選取主檔名。
    pub focus: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum View {
    #[default]
    Details,
    Grid,
    Large,
}

/// 頁籤的標色，用來把不同窗格的頁籤歸成一組。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TabColor {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Gray,
}

impl TabColor {
    pub const ALL: [Self; 7] = [
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Blue,
        Self::Purple,
        Self::Gray,
    ];

    /// 中間亮度的顏色，淺色與深色主題都看得清楚。
    pub fn rgb(self) -> egui::Color32 {
        let (r, g, b) = match self {
            Self::Red => (229, 72, 77),
            Self::Orange => (240, 130, 40),
            Self::Yellow => (222, 176, 20),
            Self::Green => (62, 166, 92),
            Self::Blue => (52, 132, 228),
            Self::Purple => (150, 94, 210),
            Self::Gray => (138, 143, 152),
        };
        egui::Color32::from_rgb(r, g, b)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Red => t("紅色"),
            Self::Orange => t("橘色"),
            Self::Yellow => t("黃色"),
            Self::Green => t("綠色"),
            Self::Blue => t("藍色"),
            Self::Purple => t("紫色"),
            Self::Gray => t("灰色"),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Tab {
    pub path: PathBuf,
    #[serde(default)]
    pub color: Option<TabColor>,
    pub sort_key: SortKey,
    pub ascending: bool,
    #[serde(default)]
    pub view: View,
    /// 圖示檢視每列的項目數，方向鍵上下移動用。
    #[serde(skip)]
    pub columns: usize,

    #[serde(skip, default = "next_id")]
    pub id: u64,
    #[serde(skip)]
    pub back: Vec<PathBuf>,
    #[serde(skip)]
    pub forward: Vec<PathBuf>,
    #[serde(skip)]
    pub entries: Vec<Entry>,
    #[serde(skip)]
    pub error: Option<String>,
    #[serde(skip)]
    pub selected: HashSet<PathBuf>,
    /// Shift 範圍選取的起點。
    #[serde(skip)]
    pub anchor: Option<PathBuf>,
    /// 鍵盤游標所在項目。
    #[serde(skip)]
    pub cursor: Option<PathBuf>,
    /// 下一次繪製時捲動到游標。
    #[serde(skip)]
    pub scroll_to_cursor: bool,
    /// 非 `None` 時路徑列處於文字編輯模式。
    #[serde(skip)]
    pub path_edit: Option<String>,
    #[serde(skip)]
    pub focus_path_edit: bool,
    #[serde(skip)]
    pub renaming: Option<Rename>,
    /// 非 `None` 時顯示篩選框，清單只列出名稱符合的項目。
    #[serde(skip)]
    pub filter: Option<String>,
    #[serde(skip)]
    pub focus_filter: bool,
    /// 進行中的滑鼠框選。
    #[serde(skip)]
    pub marquee: Option<Marquee>,
    /// 下次讀到這個項目時選取它；`true` 表示同時進入重新命名。
    #[serde(skip)]
    pub pending: Option<(PathBuf, bool)>,
    #[serde(skip)]
    pub dirty: Arc<AtomicBool>,
    #[serde(skip)]
    loading: Option<Receiver<Listing>>,
    #[serde(skip)]
    loaded: bool,
    #[serde(skip)]
    last_load: Option<Instant>,
    #[serde(skip)]
    watcher: Option<RecommendedWatcher>,
}

impl Tab {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            color: None,
            sort_key: SortKey::Name,
            ascending: true,
            view: View::Details,
            columns: 1,
            id: next_id(),
            back: Vec::new(),
            forward: Vec::new(),
            entries: Vec::new(),
            error: None,
            selected: HashSet::new(),
            anchor: None,
            cursor: None,
            scroll_to_cursor: false,
            path_edit: None,
            focus_path_edit: false,
            renaming: None,
            filter: None,
            focus_filter: false,
            marquee: None,
            pending: None,
            dirty: Arc::default(),
            loading: None,
            loaded: false,
            last_load: None,
            watcher: None,
        }
    }

    pub fn title(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    /// 每次繪製前呼叫：接收背景結果，必要時重新讀取。
    pub fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.loading
            && let Ok(listing) = rx.try_recv()
        {
            self.loading = None;
            self.loaded = true;
            self.watcher = listing.watcher;
            match listing.entries {
                Ok(mut entries) => {
                    fs::sort(&mut entries, self.sort_key, self.ascending);
                    self.entries = entries;
                    self.error = None;
                    let alive: HashSet<&PathBuf> = self.entries.iter().map(|e| &e.path).collect();
                    self.selected.retain(|p| alive.contains(p));
                    self.apply_pending();
                }
                Err(error) => {
                    self.entries.clear();
                    self.selected.clear();
                    self.error = Some(error);
                }
            }
        }
        if self.loading.is_some() {
            return;
        }
        let dirty = self.dirty.load(Ordering::Relaxed);
        if !self.loaded {
            self.reload(ctx);
        } else if dirty {
            match self.last_load.map(|t| t.elapsed()) {
                Some(elapsed) if elapsed < RELOAD_INTERVAL => {
                    ctx.request_repaint_after(RELOAD_INTERVAL - elapsed);
                }
                _ => self.reload(ctx),
            }
        }
    }

    fn apply_pending(&mut self) {
        let Some((path, rename)) = &self.pending else {
            return;
        };
        if self.entries.iter().any(|e| &e.path == path) {
            let (path, rename) = (path.clone(), *rename);
            self.pending = None;
            // 新項目不符合篩選條件時取消篩選，才看得到它
            if !self.filter_matches(path.file_name().unwrap_or_default()) {
                self.filter = None;
            }
            self.select_only(path);
            if rename {
                self.start_rename();
            }
        }
    }

    /// 開始重新命名游標所在（且已選取）的項目。
    pub fn start_rename(&mut self) {
        let target = self
            .cursor
            .as_ref()
            .filter(|c| self.selected.contains(*c))
            .or_else(|| self.selected.iter().next());
        if let Some(entry) = target.and_then(|t| self.entries.iter().find(|e| &e.path == t)) {
            self.renaming = Some(Rename {
                path: entry.path.clone(),
                text: entry.name.clone(),
                focus: true,
            });
            self.scroll_to_cursor = true;
        }
    }

    pub fn reload(&mut self, ctx: &egui::Context) {
        self.dirty.store(false, Ordering::Relaxed);
        self.last_load = Some(Instant::now());
        self.watcher = None;
        self.loading = Some(fs::load(self.path.clone(), self.dirty.clone(), ctx.clone()));
    }

    fn show(&mut self, path: PathBuf) {
        self.path = path;
        self.entries.clear();
        self.error = None;
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
        self.path_edit = None;
        self.renaming = None;
        self.filter = None;
        self.marquee = None;
        self.pending = None;
        self.loading = None;
        self.loaded = false;
        self.watcher = None;
        // 換一個新旗標，舊資料夾的監看事件不會影響新資料夾
        self.dirty = Arc::default();
    }

    pub fn navigate(&mut self, path: PathBuf) {
        if path == self.path {
            return;
        }
        self.back.push(self.path.clone());
        self.forward.clear();
        self.show(path);
    }

    pub fn go_back(&mut self) {
        if let Some(path) = self.back.pop() {
            let from = self.path.clone();
            self.forward.push(from.clone());
            self.show(path);
            self.select_only(from);
        }
    }

    pub fn go_forward(&mut self) {
        if let Some(path) = self.forward.pop() {
            self.back.push(self.path.clone());
            self.show(path);
        }
    }

    pub fn go_up(&mut self) {
        if let Some(parent) = self.path.parent().map(Path::to_path_buf) {
            let from = self.path.clone();
            self.navigate(parent);
            self.select_only(from);
        }
    }

    pub fn set_sort(&mut self, key: SortKey) {
        self.ascending = if self.sort_key == key {
            !self.ascending
        } else {
            true
        };
        self.sort_key = key;
        fs::sort(&mut self.entries, self.sort_key, self.ascending);
    }

    /// 依顯示順序回傳看得到的項目（套用隱藏檔設定與篩選）。
    pub fn visible(&self, show_hidden: bool) -> Vec<usize> {
        (0..self.entries.len())
            .filter(|&i| show_hidden || !self.entries[i].hidden)
            .filter(|&i| self.filter_matches(self.entries[i].name.as_ref()))
            .collect()
    }

    /// 以空白分隔的每個詞都要出現在名稱中，不分大小寫。
    fn filter_matches(&self, name: &std::ffi::OsStr) -> bool {
        let Some(filter) = &self.filter else {
            return true;
        };
        let name = name.to_string_lossy().to_lowercase();
        filter
            .to_lowercase()
            .split_whitespace()
            .all(|word| name.contains(word))
    }

    /// 篩選條件改變後，取消選取看不到的項目，刪除等操作才不會波及它們。
    pub fn prune_selection(&mut self, show_hidden: bool) {
        let visible: HashSet<PathBuf> = self
            .visible(show_hidden)
            .into_iter()
            .map(|i| self.entries[i].path.clone())
            .collect();
        self.selected.retain(|p| visible.contains(p));
    }

    pub fn open_filter(&mut self) {
        self.filter.get_or_insert_default();
        self.focus_filter = true;
    }

    pub fn select_only(&mut self, path: PathBuf) {
        self.selected = HashSet::from([path.clone()]);
        self.anchor = Some(path.clone());
        self.cursor = Some(path);
        self.scroll_to_cursor = true;
    }

    /// 依修飾鍵處理點選：單選、Ctrl 切換、Shift 範圍。`visible` 是目前顯示順序。
    pub fn click(&mut self, visible: &[usize], index: usize, toggle: bool, range: bool) {
        let path = self.entries[index].path.clone();
        let anchor_pos = self
            .anchor
            .as_ref()
            .and_then(|a| visible.iter().position(|&i| &self.entries[i].path == a));
        let pos = visible.iter().position(|&i| i == index);
        match (range, anchor_pos, pos) {
            (true, Some(a), Some(b)) => {
                if !toggle {
                    self.selected.clear();
                }
                for &i in &visible[a.min(b)..=a.max(b)] {
                    self.selected.insert(self.entries[i].path.clone());
                }
            }
            _ => {
                if toggle {
                    if !self.selected.remove(&path) {
                        self.selected.insert(path.clone());
                    }
                } else {
                    self.selected = HashSet::from([path.clone()]);
                }
                self.anchor = Some(path.clone());
            }
        }
        self.cursor = Some(path);
    }

    /// 方向鍵上下移動一次跨過幾個項目。
    pub fn row_step(&self) -> isize {
        match self.view {
            View::Details => 1,
            View::Grid | View::Large => self.columns.max(1) as isize,
        }
    }

    /// 鍵盤上下移動游標。
    pub fn move_cursor(&mut self, visible: &[usize], delta: isize, extend: bool) {
        if visible.is_empty() {
            return;
        }
        let current = self
            .cursor
            .as_ref()
            .and_then(|c| visible.iter().position(|&i| &self.entries[i].path == c));
        let next = match current {
            Some(p) => p.saturating_add_signed(delta).min(visible.len() - 1),
            None if delta < 0 => visible.len() - 1,
            None => 0,
        };
        self.click(visible, visible[next], false, extend);
        self.scroll_to_cursor = true;
    }

    /// 依顯示順序回傳選取的路徑。
    pub fn selection(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|e| self.selected.contains(&e.path))
            .map(|e| e.path.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab_with(names: &[&str]) -> Tab {
        let mut tab = Tab::new(PathBuf::from("root"));
        tab.entries = names
            .iter()
            .map(|n| Entry {
                name: (*n).into(),
                path: Path::new("root").join(n),
                is_dir: false,
                size: 0,
                modified: None,
                hidden: false,
            })
            .collect();
        tab
    }

    #[test]
    fn history() {
        let mut tab = Tab::new(PathBuf::from("a"));
        tab.navigate("a/b".into());
        tab.navigate("a/b/c".into());
        tab.go_back();
        assert_eq!(tab.path, PathBuf::from("a/b"));
        tab.go_forward();
        assert_eq!(tab.path, PathBuf::from("a/b/c"));
        tab.go_up();
        assert_eq!(tab.path, PathBuf::from("a/b"));
        assert!(tab.selected.contains(Path::new("a/b/c")));
        assert!(tab.forward.is_empty());
    }

    #[test]
    fn filter_hides_and_deselects() {
        let mut tab = tab_with(&["Report 2026.pdf", "report.txt", "notes.txt"]);
        let visible = tab.visible(false);
        tab.click(&visible, 0, false, false);
        tab.click(&visible, 2, false, true);
        tab.filter = Some("REPORT txt".into());
        assert_eq!(tab.visible(false), [1]);
        tab.prune_selection(false);
        assert_eq!(tab.selection(), [Path::new("root").join("report.txt")]);
        tab.navigate("elsewhere".into());
        assert!(tab.filter.is_none());
    }

    #[test]
    fn selection_modifiers() {
        let mut tab = tab_with(&["a", "b", "c", "d"]);
        let visible = tab.visible(false);
        tab.click(&visible, 1, false, false);
        tab.click(&visible, 3, false, true);
        assert_eq!(tab.selection().len(), 3);
        tab.click(&visible, 2, true, false);
        assert_eq!(tab.selection().len(), 2);
        tab.click(&visible, 0, false, false);
        assert_eq!(tab.selection(), [Path::new("root").join("a")]);
    }
}
