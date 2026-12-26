//! 設定的內容與讀寫：所有視窗共用的（最愛與偏好設定），以及每個視窗各自的版面。
//! 哪個視窗用哪個檔案見 [`crate::session`]。
//!
//! 用 RON 而不是 JSON：`DockState` 裡尚未繪製的節點矩形含有無限大，JSON 無法往返。

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_dock::DockState;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::settings::Prefs;
use crate::sidebar;
use crate::tab::Tab;

/// 0.2.3 以前的設定檔，所有內容都在一起。只讀不寫，內容沿用到新的檔案。
pub const LEGACY: &str = "layout.ron";
const SHARED: &str = "settings.ron";
/// 寫入失敗後隔多久再試。
const RETRY: Duration = Duration::from_secs(5);

/// 一個視窗的版面、大小與顯示狀態。
#[derive(Serialize, Deserialize)]
pub struct Window {
    pub window_size: [f32; 2],
    pub show_hidden: bool,
    #[serde(default = "yes")]
    pub show_sidebar: bool,
    #[serde(default = "sidebar_width")]
    pub sidebar_width: f32,
    /// 側邊欄的「快速存取」與「最愛」是否展開。
    #[serde(default = "yes")]
    pub quick_open: bool,
    #[serde(default = "yes")]
    pub favorites_open: bool,
    pub dock: Option<DockState<Tab>>,
    #[serde(default)]
    pub show_preview: bool,
    #[serde(default = "preview_width")]
    pub preview_width: f32,
    /// 預覽窗格的配色與底色。
    #[serde(default)]
    pub preview_colors: String,
}

fn yes() -> bool {
    true
}

fn sidebar_width() -> f32 {
    200.0
}

fn preview_width() -> f32 {
    280.0
}

impl Default for Window {
    fn default() -> Self {
        Self {
            window_size: [1100.0, 700.0],
            show_hidden: false,
            show_sidebar: yes(),
            sidebar_width: sidebar_width(),
            quick_open: yes(),
            favorites_open: yes(),
            dock: None,
            show_preview: false,
            preview_width: preview_width(),
            preview_colors: String::new(),
        }
    }
}

/// mfm 的設定資料夾。
pub fn dir() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "mfm")?;
    Some(dirs.config_dir().to_path_buf())
}

/// 所有視窗共用的設定。
#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Shared {
    /// `None` 表示尚未自訂，使用系統的常用資料夾。
    pub favorites: Option<Vec<PathBuf>>,
    pub prefs: Prefs,
}

impl Shared {
    fn read(dir: &Path) -> Option<Self> {
        let mut shared: Self = read(&dir.join(SHARED))?;
        shared.fill_favorites();
        Some(shared)
    }

    /// 舊版的設定檔。
    fn read_legacy(dir: &Path) -> Option<Self> {
        let path = dir.join(LEGACY);
        let mut shared: Self = read(&path)?;
        // 更早的版本把「與 FEditor 相同」記在底色設定裡
        if read::<Window>(&path).is_some_and(|w| w.preview_colors == "feditor") {
            shared.prefs.share_feditor = true;
        }
        shared.fill_favorites();
        Some(shared)
    }

    fn fill_favorites(&mut self) {
        self.favorites
            .get_or_insert_with(sidebar::default_favorites);
    }

    /// 把 `base` 到 `mine` 的變更套用到 `self`：只動改過的項目，其他視窗同時改的才會留著。
    fn merge(&mut self, base: &Self, mine: &Self) {
        let list = |shared: &Self| shared.favorites.clone().unwrap_or_default();
        let (old, new, disk) = (list(base), list(mine), list(self));
        if disk == old {
            self.favorites = Some(new);
        } else if new != old {
            let mut merged = disk;
            merged.retain(|p| new.contains(p) || !old.contains(p));
            for path in new {
                if !old.contains(&path) && !merged.contains(&path) {
                    merged.push(path);
                }
            }
            self.favorites = Some(merged);
        }
        self.prefs.merge(&base.prefs, &mine.prefs);
    }
}

/// 共用設定的檔案：自己的變更立刻寫入，其他視窗的變更立刻讀進來。
pub struct Store {
    dir: Option<PathBuf>,
    /// 上次讀到或寫入的內容。
    known: Shared,
    changed: Arc<AtomicBool>,
    watcher: Option<RecommendedWatcher>,
    failed: Option<Instant>,
}

impl Store {
    pub fn open(dir: Option<PathBuf>) -> Self {
        let read = |dir: &PathBuf| {
            Shared::read(dir).or_else(|| {
                let shared = Shared::read_legacy(dir)?;
                write(&dir.join(SHARED), &shared);
                Some(shared)
            })
        };
        let known = dir.as_ref().and_then(read).unwrap_or_else(|| {
            let mut shared = Shared::default();
            shared.fill_favorites();
            shared
        });
        Self {
            dir,
            known,
            changed: Arc::default(),
            watcher: None,
            failed: None,
        }
    }

    pub fn current(&self) -> &Shared {
        &self.known
    }

    /// 開始監看其他視窗的變更。
    pub fn watch(&mut self, ctx: &egui::Context) {
        let Some(dir) = &self.dir else { return };
        let (changed, ctx) = (self.changed.clone(), ctx.clone());
        let handler = move |event: notify::Result<notify::Event>| {
            // 讀取檔案也會有事件，不排除的話會一直重讀
            let ours = event
                .is_ok_and(|e| !e.kind.is_access() && e.paths.iter().any(|p| p.ends_with(SHARED)));
            if ours {
                changed.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
        };
        // 存檔是換掉整個檔案，所以要監看資料夾
        self.watcher = std::fs::create_dir_all(dir)
            .ok()
            .and_then(|()| notify::recommended_watcher(handler).ok())
            .and_then(|mut w| w.watch(dir, RecursiveMode::NonRecursive).ok().map(|()| w));
    }

    /// 每一幀呼叫：`mine` 有變更就存檔，其他視窗有變更就回傳新的內容。
    /// `poll` 表示不等監看的通知，直接讀檔（有些網路磁碟沒有通知）。
    pub fn sync(&mut self, mine: &Shared, poll: bool) -> Option<Shared> {
        let dir = self.dir.as_ref()?;
        if *mine != self.known {
            if self.failed.is_some_and(|at| at.elapsed() < RETRY) {
                return None;
            }
            let _lock = lock(dir);
            let mut merged = Shared::read(dir).unwrap_or_else(|| self.known.clone());
            merged.merge(&self.known, mine);
            if !write(&dir.join(SHARED), &merged) {
                self.failed = Some(Instant::now());
                return None;
            }
            self.failed = None;
            self.known = merged;
        } else if self.changed.swap(false, Ordering::Relaxed) || poll {
            self.known = Shared::read(dir)?;
        }
        (self.known != *mine).then(|| self.known.clone())
    }
}

/// 各個視窗輪流更動設定資料夾用的鎖，回傳值丟棄時解除。
/// 檔案系統不支援鎖定時照常進行。
pub fn lock(dir: &Path) -> Option<File> {
    std::fs::create_dir_all(dir).ok()?;
    let file = open_lock(&dir.join("lock")).ok()?;
    file.lock().ok()?;
    Some(file)
}

/// 開啟鎖定用的檔案。不能清空內容：Windows 不允許更動被鎖住的檔案。
pub fn open_lock(path: &Path) -> std::io::Result<File> {
    File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

pub fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    ron::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn write(path: &Path, value: &impl Serialize) -> bool {
    ron::to_string(value).is_ok_and(|text| write_text(path, &text))
}

/// 先寫暫存檔再改名，避免寫到一半中斷時毀掉原本的設定。
pub fn write_text(path: &Path, text: &str) -> bool {
    let tmp = path.with_extension("tmp");
    path.parent()
        .is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
        && std::fs::write(&tmp, text).is_ok()
        && std::fs::rename(&tmp, path).is_ok()
}

/// 測試用的空資料夾。
#[cfg(test)]
pub fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mfm-config-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab::TabColor;

    #[test]
    fn reads_settings_without_sidebar_fields() {
        let old = "(window_size: (800.0, 600.0), show_hidden: true, dock: None)";
        let config: Window = ron::from_str(old).unwrap();
        assert!(config.show_sidebar && config.show_hidden);
        assert!(ron::from_str::<Shared>(old).unwrap().favorites.is_none());
        assert!(config.quick_open && config.favorites_open);
    }

    #[test]
    fn tab_color_round_trip() {
        // 舊版的頁籤沒有標色欄位
        let old = r#"(path: "a", sort_key: Name, ascending: true)"#;
        let mut tab: Tab = ron::from_str(old).unwrap();
        assert_eq!(tab.color, None);
        tab.color = Some(TabColor::Green);
        let back: Tab = ron::from_str(&ron::to_string(&tab).unwrap()).unwrap();
        assert_eq!(back.color, Some(TabColor::Green));
    }

    #[test]
    fn layout_round_trip() {
        let mut dock = DockState::new(vec![Tab::new(PathBuf::from(r"C:\a"))]);
        dock.main_surface_mut().split_right(
            egui_dock::NodeIndex::root(),
            0.5,
            vec![Tab::new(PathBuf::from(r"C:\中文"))],
        );
        let config = Window {
            dock: Some(dock),
            ..Default::default()
        };
        let text = ron::to_string(&config).unwrap();
        let back: Window = ron::from_str(&text).unwrap();
        let paths: Vec<_> = back
            .dock
            .unwrap()
            .iter_all_tabs()
            .map(|(_, t)| t.path.clone())
            .collect();
        assert_eq!(paths.len(), 2);
        assert!(paths.contains(&PathBuf::from(r"C:\中文")));
    }

    fn shared(favorites: &[&str]) -> Shared {
        Shared {
            favorites: Some(favorites.iter().map(PathBuf::from).collect()),
            prefs: Prefs::default(),
        }
    }

    /// 0.2.3 寫出來的檔案，含尚未繪製的版面（座標是無限大）。
    fn legacy_text(preview_colors: &str) -> String {
        let window = Window {
            window_size: [900.0, 650.0],
            dock: Some(DockState::new(vec![
                Tab::new("a".into()),
                Tab::new("b".into()),
            ])),
            preview_colors: preview_colors.into(),
            ..Default::default()
        };
        let text = ron::to_string(&window).unwrap();
        let rest = text.strip_prefix('(').unwrap();
        format!(
            "(favorites:Some([\"x\",\"y\"]),\
             prefs:(language:English,appearance:Dark,light_scheme:\"L\",\
             dark_scheme:\"D\",share_feditor:false),{rest}"
        )
    }

    #[test]
    fn legacy_file_is_split() {
        let dir = temp_dir("legacy");
        std::fs::write(dir.join(LEGACY), legacy_text("")).unwrap();
        let store = Store::open(Some(dir.clone()));
        assert_eq!(store.current().favorites, shared(&["x", "y"]).favorites);
        assert!(store.current().prefs.appearance == crate::settings::Appearance::Dark);
        assert_eq!(store.current().prefs.dark_scheme, "D");
        let window: Window = read(&dir.join(LEGACY)).unwrap();
        assert_eq!(window.window_size, [900.0, 650.0]);
        assert_eq!(window.dock.unwrap().iter_all_tabs().count(), 2);
        // 之後以新的檔案為準
        std::fs::remove_file(dir.join(LEGACY)).unwrap();
        let store = Store::open(Some(dir.clone()));
        assert_eq!(store.current().favorites, shared(&["x", "y"]).favorites);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn oldest_feditor_choice_is_kept() {
        let dir = temp_dir("feditor");
        std::fs::write(dir.join(LEGACY), legacy_text("feditor")).unwrap();
        assert!(Store::open(Some(dir.clone())).current().prefs.share_feditor);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn changes_reach_other_windows() {
        let dir = temp_dir("sync");
        write(&dir.join(SHARED), &shared(&["x", "y"]));
        let mut a = Store::open(Some(dir.clone()));
        let mut b = Store::open(Some(dir.clone()));
        let mut mine = a.current().clone();
        let mut other = b.current().clone();
        assert!(a.sync(&mine, true).is_none());

        // 兩個視窗同時改不同的東西，兩邊的變更都要留著
        mine.favorites = shared(&["y", "a"]).favorites;
        mine.prefs.light_scheme = "L".into();
        other.favorites = shared(&["x", "y", "b"]).favorites;
        other.prefs.dark_scheme = "D".into();
        assert!(a.sync(&mine, false).is_none());
        let merged = b.sync(&other, false).unwrap();
        assert_eq!(merged.favorites, shared(&["y", "a", "b"]).favorites);
        assert_eq!(merged.prefs.light_scheme, "L");
        assert_eq!(merged.prefs.dark_scheme, "D");
        assert!(a.sync(&mine, true).unwrap() == merged);
        assert!(a.sync(&merged, true).is_none());

        // 只改順序也要傳過去
        let sorted = Shared {
            favorites: shared(&["b", "a", "y"]).favorites,
            ..merged.clone()
        };
        assert!(b.sync(&sorted, false).is_none());
        assert!(a.sync(&merged, true).unwrap() == sorted);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn watcher_reports_changes() {
        let dir = temp_dir("watch");
        write(&dir.join(SHARED), &shared(&["x"]));
        let mut a = Store::open(Some(dir.clone()));
        let mut b = Store::open(Some(dir.clone()));
        a.watch(&egui::Context::default());
        let mine = a.current().clone();
        assert!(b.sync(&shared(&["x", "new"]), false).is_none());
        let start = Instant::now();
        let got = loop {
            if let Some(got) = a.sync(&mine, false) {
                break got;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "沒有收到通知");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(got == shared(&["x", "new"]));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
