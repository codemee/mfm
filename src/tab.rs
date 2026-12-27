//! 單一頁籤的狀態：目前路徑、前後歷史、排序與選取。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use eframe::egui;
use serde::{Deserialize, Serialize};

use crate::fs::{self, Entry, Listing, SortKey};
use crate::i18n::t;
use crate::platform::{self, Space};
use crate::search::{self, Message, Query, Recheck, Words};
use crate::views::marquee::Marquee;

/// 連續的檔案變動（例如複製大量檔案）最多每隔這麼久重讀一次。
const RELOAD_INTERVAL: Duration = Duration::from_millis(400);

/// 磁碟的剩餘空間多久查一次。
const SPACE_INTERVAL: Duration = Duration::from_secs(10);

/// 停止打字這麼久之後才開始搜尋子資料夾。
const SEARCH_DELAY: Duration = Duration::from_millis(250);

/// 隔這麼久沒有再打字，下一個字就重新開始找。
const TYPING_PAUSE: Duration = Duration::from_secs(1);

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

/// 在清單上直接打字找項目時，已經打的字。
struct Typed {
    text: String,
    last: Instant,
    /// 打完之後游標停在哪裡；游標被移到別處就重新開始。
    cursor: Option<PathBuf>,
}

/// 子資料夾的搜尋；存在期間 `Tab::entries` 是搜尋結果。
struct Search {
    query: Query,
    /// 還沒搜尋完時才有。
    task: Option<search::Task>,
    /// 目前資料夾的內容，結束搜尋時放回 `Tab::entries`。
    listing: Vec<Entry>,
    /// 這次搜尋已經找到的項目。
    found: Vec<Entry>,
    /// `Tab::entries` 還是換條件之前的內容，收到新的結果時清掉。
    outdated: bool,
    /// 檔案有變動，要用同樣的條件再找一次。
    stale: bool,
    truncated: bool,
    unreadable: usize,
}

/// 離開搜尋結果時記下來，按「上一頁」可以回到同一個搜尋。
struct LeftSearch {
    folder: PathBuf,
    text: String,
    cursor: Option<PathBuf>,
}

/// 搜尋的進度，顯示在狀態列。
pub struct SearchStatus {
    pub running: bool,
    pub truncated: bool,
    pub unreadable: usize,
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

/// 頁籤與路徑列上的名稱；磁碟根目錄沒有名稱，顯示整個路徑。
pub fn display_name(path: &Path) -> String {
    if platform::is_trash(path) {
        return platform::trash_name().to_owned();
    }
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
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
    #[serde(skip)]
    typed: Option<Typed>,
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
    /// 篩選框的文字也用來找子資料夾裡的項目。
    #[serde(skip)]
    pub deep: bool,
    #[serde(skip)]
    search: Option<Search>,
    /// 條件剛改變，到這個時間還沒再變就開始搜尋。
    #[serde(skip)]
    search_due: Option<(Query, Instant)>,
    #[serde(skip)]
    left_search: Option<LeftSearch>,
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
    watcher: Option<platform::Watch>,
    /// 目前資料夾所在磁碟的空間。
    #[serde(skip)]
    pub space: Option<Space>,
    #[serde(skip)]
    space_loading: Option<Receiver<Option<Space>>>,
    #[serde(skip)]
    space_loaded_at: Option<Instant>,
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
            typed: None,
            scroll_to_cursor: false,
            path_edit: None,
            focus_path_edit: false,
            renaming: None,
            filter: None,
            focus_filter: false,
            deep: false,
            search: None,
            search_due: None,
            left_search: None,
            marquee: None,
            pending: None,
            dirty: Arc::default(),
            loading: None,
            loaded: false,
            last_load: None,
            watcher: None,
            space: None,
            space_loading: None,
            space_loaded_at: None,
        }
    }

    pub fn title(&self) -> String {
        display_name(&self.path)
    }

    /// 這個頁籤顯示的是資源回收筒，不是真正的資料夾。
    pub fn is_trash(&self) -> bool {
        platform::is_trash(&self.path)
    }

    /// 路徑列改成文字輸入。
    pub fn edit_path(&mut self) {
        self.path_edit = Some(if self.is_trash() {
            platform::trash_name().to_owned()
        } else {
            self.path.display().to_string()
        });
        self.focus_path_edit = true;
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some() || self.search_status().is_some_and(|s| s.running)
    }

    /// 每次繪製前呼叫：接收背景結果，必要時重新讀取。
    pub fn poll(&mut self, ctx: &egui::Context, show_hidden: bool) {
        self.poll_space(ctx);
        self.poll_search(ctx, show_hidden);
        if let Some(rx) = &self.loading
            && let Ok(listing) = rx.try_recv()
        {
            self.loading = None;
            self.loaded = true;
            self.watcher = listing.watcher;
            match listing.entries {
                Ok(mut entries) => {
                    self.error = None;
                    if let Some(search) = &mut self.search {
                        search.listing = entries;
                        return;
                    }
                    fs::sort(&mut entries, self.sort_key, self.ascending);
                    self.entries = entries;
                    let alive: HashSet<&PathBuf> = self.entries.iter().map(|e| &e.path).collect();
                    self.selected.retain(|p| alive.contains(p));
                    self.apply_pending();
                }
                Err(error) => {
                    self.search = None;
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
            self.load(ctx);
        } else if dirty && self.search.is_none() {
            // 搜尋中看不到目前資料夾的內容，結束搜尋時再重讀
            match self.last_load.map(|t| t.elapsed()) {
                Some(elapsed) if elapsed < RELOAD_INTERVAL => {
                    ctx.request_repaint_after(RELOAD_INTERVAL - elapsed);
                }
                _ => self.load(ctx),
            }
        }
    }

    /// 在背景查詢剩餘空間；資料夾有變動或隔一段時間就再查一次。
    fn poll_space(&mut self, ctx: &egui::Context) {
        // 資源回收筒不屬於某一個磁碟
        if self.is_trash() {
            return;
        }
        if let Some(rx) = &self.space_loading {
            match rx.try_recv() {
                Ok(space) => self.space = space,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {}
            }
            self.space_loading = None;
        }
        let due = self.space_loaded_at.map(|t| t + SPACE_INTERVAL);
        if due.is_some_and(|due| due > Instant::now()) {
            return;
        }
        let (tx, rx) = channel();
        let (path, ctx) = (self.path.clone(), ctx.clone());
        let old = self.space;
        std::thread::spawn(move || {
            let space = platform::space(&path);
            let _ = tx.send(space);
            if space != old {
                ctx.request_repaint();
            }
        });
        self.space_loading = Some(rx);
        self.space_loaded_at = Some(Instant::now());
    }

    fn apply_pending(&mut self) {
        let Some((path, rename)) = &self.pending else {
            return;
        };
        if self.entries.iter().any(|e| &e.path == path) {
            let (path, rename) = (path.clone(), *rename);
            self.pending = None;
            // 新項目不符合篩選條件時取消篩選，才看得到它
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if !self.words().matches(&name) {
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
        if self.is_trash() {
            return;
        }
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

    /// 檔案操作結束後呼叫：下次繪製時重讀，搜尋結果也重新找一次。
    pub fn mark_changed(&mut self) {
        self.dirty.store(true, Ordering::Relaxed);
        if let Some(search) = &mut self.search {
            search.stale = true;
        }
    }

    /// 使用者要求重新整理。
    pub fn reload(&mut self, ctx: &egui::Context) {
        if self.search.is_some() {
            self.mark_changed();
        } else {
            self.load(ctx);
        }
    }

    fn load(&mut self, ctx: &egui::Context) {
        self.dirty.store(false, Ordering::Relaxed);
        self.last_load = Some(Instant::now());
        self.space_loaded_at = None;
        self.watcher = None;
        self.loading = Some(fs::load(self.path.clone(), self.dirty.clone(), ctx.clone()));
    }

    /// 篩選框的條件。
    fn words(&self) -> Words {
        Words::new(self.filter.as_deref().unwrap_or_default())
    }

    /// 清單目前是不是子資料夾的搜尋結果。
    pub fn is_search(&self) -> bool {
        self.search.is_some()
    }

    /// 沒有搜尋子資料夾時為 `None`。
    pub fn search_status(&self) -> Option<SearchStatus> {
        let search = self.search.as_ref();
        if search.is_none() && self.search_due.is_none() {
            return None;
        }
        Some(SearchStatus {
            running: self.search_due.is_some() || search.is_some_and(|s| s.task.is_some()),
            truncated: search.is_some_and(|s| s.truncated),
            unreadable: search.map_or(0, |s| s.unreadable),
        })
    }

    /// 搜尋結果所在的資料夾，相對於目前資料夾；就在目前資料夾時為空字串。
    pub fn location(&self, entry: &Entry) -> String {
        let folder = entry.path.parent().unwrap_or(&entry.path);
        let folder = folder.strip_prefix(&self.path).unwrap_or(folder);
        folder.display().to_string()
    }

    /// 依篩選框的內容開始、更換或結束子資料夾的搜尋，並接收找到的項目。
    fn poll_search(&mut self, ctx: &egui::Context, show_hidden: bool) {
        // 新建立的資料夾在目前資料夾裡，回到那裡才能命名
        if self.deep && matches!(self.pending, Some((_, true))) {
            self.filter = None;
        }
        // 資源回收筒裡的資料夾不能瀏覽，也就不能搜尋
        self.deep &= self.filter.is_some() && !self.is_trash();
        let words = self.words();
        if !self.deep || words.is_empty() {
            self.search_due = None;
            self.end_search();
            return;
        }
        let query = Query {
            words,
            hidden: show_hidden,
        };
        let current = self.search.as_ref().filter(|s| s.query == query);
        if let Some(stale) = current.map(|s| s.stale) {
            self.search_due = None;
            if stale {
                self.start_search(ctx, query, true);
            }
        } else {
            let now = Instant::now();
            let due = match &self.search_due {
                Some((waiting, due)) if *waiting == query => *due,
                _ => now + SEARCH_DELAY,
            };
            if due <= now {
                self.search_due = None;
                self.start_search(ctx, query, false);
            } else {
                self.search_due = Some((query, due));
                ctx.request_repaint_after(due - now);
            }
        }
        self.receive_found();
    }

    /// `again` 表示條件沒變，找完之前先保留目前的結果。
    fn start_search(&mut self, ctx: &egui::Context, query: Query, again: bool) {
        let recheck = if again {
            Recheck {
                listed: self.entries.iter().map(|e| e.path.clone()).collect(),
                renamed: self.pending.as_ref().map(|(path, _)| path.clone()),
            }
        } else {
            Recheck::default()
        };
        let listing = match self.search.take() {
            Some(search) => search.listing,
            None => self.entries.clone(),
        };
        let task = search::start(self.path.clone(), query.clone(), recheck, ctx.clone());
        self.search = Some(Search {
            query,
            task: Some(task),
            listing,
            found: Vec::new(),
            outdated: !again,
            stale: false,
            truncated: false,
            unreadable: 0,
        });
    }

    fn receive_found(&mut self) {
        let Some(search) = &mut self.search else {
            return;
        };
        let messages: Vec<Message> = match &search.task {
            Some(task) => task.messages.try_iter().collect(),
            None => return,
        };
        if messages.is_empty() {
            return;
        }
        for message in messages {
            match message {
                Message::Rechecked { missing, renamed } => {
                    self.entries.retain(|e| !missing.contains(&e.path));
                    self.selected.retain(|p| !missing.contains(p));
                    self.entries.extend(renamed);
                }
                Message::Found(entries) => {
                    if std::mem::take(&mut search.outdated) {
                        self.entries.clear();
                    }
                    let listed: HashSet<&PathBuf> = self.entries.iter().map(|e| &e.path).collect();
                    let new: Vec<Entry> = entries
                        .iter()
                        .filter(|e| !listed.contains(&e.path))
                        .cloned()
                        .collect();
                    self.entries.extend(new);
                    search.found.extend(entries);
                }
                Message::Done {
                    truncated,
                    unreadable,
                } => {
                    search.task = None;
                    search.truncated = truncated;
                    search.unreadable = unreadable;
                    self.entries = std::mem::take(&mut search.found);
                    let alive: HashSet<&PathBuf> = self.entries.iter().map(|e| &e.path).collect();
                    self.selected.retain(|p| alive.contains(p));
                }
            }
        }
        let done = search.task.is_none();
        fs::sort(&mut self.entries, self.sort_key, self.ascending);
        self.apply_pending();
        if done {
            // 改名後不再符合條件，不用繼續等
            self.pending = None;
        }
    }

    /// 放回目前資料夾的內容。
    fn end_search(&mut self) {
        let Some(search) = self.search.take() else {
            return;
        };
        self.entries = search.listing;
        fs::sort(&mut self.entries, self.sort_key, self.ascending);
        let alive: HashSet<&PathBuf> = self.entries.iter().map(|e| &e.path).collect();
        self.selected.retain(|p| alive.contains(p));
        self.marquee = None;
        self.renaming = None;
    }

    fn show(&mut self, path: PathBuf) {
        if self.deep
            && let Some(text) = self.filter.take().filter(|f| !f.trim().is_empty())
        {
            self.left_search = Some(LeftSearch {
                folder: self.path.clone(),
                text,
                cursor: self.cursor.take(),
            });
        }
        self.deep = false;
        self.search = None;
        self.search_due = None;
        self.path = path;
        self.entries.clear();
        self.error = None;
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
        self.typed = None;
        self.path_edit = None;
        self.renaming = None;
        self.filter = None;
        self.marquee = None;
        self.pending = None;
        self.loading = None;
        self.loaded = false;
        self.watcher = None;
        self.space = None;
        self.space_loading = None;
        self.space_loaded_at = None;
        // 換一個新旗標，舊資料夾的監看事件不會影響新資料夾
        self.dirty = Arc::default();
    }

    pub fn navigate(&mut self, path: PathBuf) {
        if path == self.path {
            // 已經在這裡，只需要離開搜尋結果
            if self.deep {
                self.filter = None;
            }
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
            match self.left_search.take() {
                Some(left) if left.folder == self.path => {
                    let query = Query {
                        words: Words::new(&left.text),
                        hidden: false,
                    };
                    self.filter = Some(left.text);
                    self.deep = true;
                    self.search_due = Some((query, Instant::now()));
                    self.select_only(left.cursor.unwrap_or(from));
                }
                other => {
                    self.left_search = other;
                    self.select_only(from);
                }
            }
        }
    }

    /// 切換到 `path` 所在的資料夾並選取它。
    pub fn locate(&mut self, path: PathBuf) {
        let Some(parent) = path.parent().map(Path::to_path_buf) else {
            return;
        };
        if parent == self.path {
            self.filter = None;
        } else {
            self.navigate(parent);
        }
        self.select_only(path);
    }

    pub fn go_forward(&mut self) {
        if let Some(path) = self.forward.pop() {
            self.back.push(self.path.clone());
            self.show(path);
        }
    }

    pub fn go_up(&mut self) {
        if self.is_trash() {
            return;
        }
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
        let words = self.words();
        (0..self.entries.len())
            .filter(|&i| show_hidden || !self.entries[i].hidden)
            .filter(|&i| words.matches(&self.entries[i].name))
            .collect()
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

    /// 顯示篩選框；`deep` 表示連子資料夾一起找。
    pub fn open_filter(&mut self, deep: bool) {
        self.filter.get_or_insert_default();
        self.deep = deep;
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

    /// 在清單上打字：選取名稱開頭相符的項目，不分大小寫，找到底再從頭找。
    ///
    /// 連續打的字合起來比對；重複按同一個字，會輪流選取以它開頭的項目。
    pub fn type_ahead(&mut self, visible: &[usize], input: &str, now: Instant) {
        let going_on = self
            .typed
            .take()
            .filter(|t| now.duration_since(t.last) < TYPING_PAUSE && t.cursor == self.cursor);
        let continued = going_on.is_some();
        let mut text = going_on.map(|t| t.text).unwrap_or_default();
        text += &input.to_lowercase();
        if !continued {
            // 檔名很少以空白開頭，單獨按空白鍵不算
            text = text.trim_start().to_owned();
        }
        let Some(first) = text.chars().next() else {
            return;
        };
        let current = self
            .cursor
            .as_ref()
            .and_then(|c| visible.iter().position(|&i| &self.entries[i].path == c));
        let next = current.map_or(0, |p| p + 1);
        let find = |prefix: &str, start: usize| {
            let (before, after) = visible.split_at(start);
            let mut order = after.iter().chain(before);
            order.find(|&&i| self.entries[i].name.to_lowercase().starts_with(prefix))
        };
        // 接著打的時候，目前的項目仍然相符就留在原處
        let start = if continued {
            current.unwrap_or(0)
        } else {
            next
        };
        let found = find(&text, start).or_else(|| {
            let repeated = text.chars().all(|c| c == first);
            repeated.then(|| find(first.encode_utf8(&mut [0; 4]), next))?
        });
        if let Some(&index) = found {
            self.select_only(self.entries[index].path.clone());
        }
        self.typed = Some(Typed {
            text,
            last: now,
            cursor: self.cursor.clone(),
        });
    }

    /// 依顯示順序回傳選取的路徑。
    ///
    /// 搜尋結果可能同時選到資料夾和它裡面的項目，這時只算外層的資料夾，
    /// 搬移、刪除等操作才不會處理兩次。
    pub fn selection(&self) -> Vec<PathBuf> {
        let nested = |path: &Path| {
            let mut above = path.ancestors().skip(1);
            above.any(|folder| self.selected.contains(folder))
        };
        self.entries
            .iter()
            .filter(|e| self.selected.contains(&e.path))
            .filter(|e| self.search.is_none() || !nested(&e.path))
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
                trashed: None,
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

    #[test]
    fn typing_selects_by_prefix() {
        let mut tab = tab_with(&[
            "Music",
            "alpha.txt",
            "Report 1.txt",
            "report 2.txt",
            "rust.md",
            "報告.txt",
        ]);
        let visible = tab.visible(false);
        let start = Instant::now();
        let mut now = start;
        let mut press = |tab: &mut Tab, input: &str, wait: u64| {
            now += Duration::from_millis(wait);
            tab.type_ahead(&visible, input, now);
            let selected = tab.selection();
            let name = selected.first().and_then(|p| p.file_name());
            assert!(selected.len() < 2);
            name.map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let (long, short) = (2000, 100);
        assert_eq!(press(&mut tab, " ", long), "");
        // 連續打的字合起來比對，不分大小寫
        assert_eq!(press(&mut tab, "R", long), "Report 1.txt");
        assert_eq!(press(&mut tab, "u", short), "rust.md");
        // 沒有相符的項目時留在原處
        assert_eq!(press(&mut tab, "x", short), "rust.md");
        // 停頓之後重新開始，從下一個項目找起，到底再從頭
        assert_eq!(press(&mut tab, "r", long), "Report 1.txt");
        assert_eq!(press(&mut tab, "r", long), "report 2.txt");
        // 重複同一個字輪流選取
        assert_eq!(press(&mut tab, "r", short), "rust.md");
        assert_eq!(press(&mut tab, "r", short), "Report 1.txt");
        // 名稱中間的空白也能打
        assert_eq!(press(&mut tab, "report", long), "report 2.txt");
        assert_eq!(press(&mut tab, " ", short), "report 2.txt");
        assert_eq!(press(&mut tab, "1", short), "Report 1.txt");
        // 游標移到別處後重新開始
        tab.move_cursor(&visible, 1, false);
        assert_eq!(press(&mut tab, "m", short), "Music");
        assert_eq!(press(&mut tab, "報", long), "報告.txt");
        assert!(tab.scroll_to_cursor);
    }

    #[test]
    fn typing_skips_filtered_items() {
        let mut tab = tab_with(&["a1.txt", "a2.md", "a3.txt"]);
        tab.filter = Some("txt".into());
        let visible = tab.visible(false);
        let now = Instant::now();
        tab.type_ahead(&visible, "a", now);
        tab.type_ahead(&visible, "a", now);
        assert_eq!(tab.selection(), [Path::new("root").join("a3.txt")]);
        tab.type_ahead(&[], "a", now);
    }

    /// 反覆更新到讀取與搜尋都結束。
    fn settle(tab: &mut Tab) {
        let ctx = egui::Context::default();
        let limit = Instant::now() + Duration::from_secs(20);
        loop {
            tab.poll(&ctx, false);
            // 搜尋中不會重讀目前資料夾
            if !tab.is_loading() && (tab.is_search() || !tab.dirty.load(Ordering::Relaxed)) {
                return;
            }
            assert!(Instant::now() < limit, "等太久");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn names(tab: &Tab) -> Vec<&str> {
        let visible = tab.visible(false).into_iter();
        visible.map(|i| tab.entries[i].name.as_str()).collect()
    }

    #[test]
    fn searches_subfolders_and_comes_back() {
        let dir = std::env::temp_dir().join(format!("mfm-tab-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("sub");
        std::fs::create_dir_all(sub.join("x-deep")).unwrap();
        for file in ["x1.txt", "top.md", "sub/x2.txt", "sub/x-deep/x3.txt"] {
            std::fs::write(dir.join(file), "").unwrap();
        }
        let mut tab = Tab::new(dir.clone());
        settle(&mut tab);
        assert_eq!(names(&tab), ["sub", "top.md", "x1.txt"]);

        tab.open_filter(true);
        tab.filter = Some("X".into());
        settle(&mut tab);
        assert!(tab.is_search());
        assert_eq!(names(&tab), ["x-deep", "x1.txt", "x2.txt", "x3.txt"]);
        let place = |name: &str| {
            let entry = tab.entries.iter().find(|e| e.name == name).unwrap();
            PathBuf::from(tab.location(entry))
        };
        assert_eq!(place("x1.txt"), PathBuf::new());
        assert_eq!(place("x3.txt"), Path::new("sub").join("x-deep"));

        // 選到資料夾時，裡面的項目不重複處理
        tab.selected = tab.entries.iter().map(|e| e.path.clone()).collect();
        assert_eq!(tab.selection().len(), 3);

        // 檔案操作之後結果跟著更新；改名的項目仍然選取
        std::fs::remove_file(dir.join("x1.txt")).unwrap();
        std::fs::rename(sub.join("x2.txt"), sub.join("x9.txt")).unwrap();
        tab.pending = Some((sub.join("x9.txt"), false));
        tab.mark_changed();
        settle(&mut tab);
        assert_eq!(names(&tab), ["x-deep", "x3.txt", "x9.txt"]);
        assert_eq!(tab.selection(), [sub.join("x9.txt")]);

        // 到所在的資料夾看看，再回到同一個搜尋
        tab.locate(sub.join("x9.txt"));
        settle(&mut tab);
        assert_eq!((&tab.path, tab.is_search()), (&sub, false));
        assert_eq!(tab.selection(), [sub.join("x9.txt")]);
        tab.go_back();
        settle(&mut tab);
        assert_eq!(names(&tab), ["x-deep", "x3.txt", "x9.txt"]);
        assert_eq!(tab.selection(), [sub.join("x9.txt")]);

        // 改成只篩選目前資料夾
        tab.open_filter(false);
        settle(&mut tab);
        assert!(!tab.is_search() && names(&tab).is_empty());
        tab.filter = None;
        assert_eq!(names(&tab), ["sub", "top.md"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
