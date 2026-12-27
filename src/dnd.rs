//! 檔案拖放的共用狀態與規則（與平台無關）。
//!
//! 作業系統的拖放通知發生在繪製之外，所以介面每一幀公布「哪塊區域代表哪個資料夾」，
//! 平台層收到通知時據此查詢，放下的結果再排隊交給介面處理。

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui::{Pos2, Rect};

use crate::platform;

/// 可以放下檔案的區域。後面的項目蓋在前面的上面。
pub struct Zone {
    pub rect: Rect,
    pub folder: PathBuf,
    /// 放下的資料夾加到最愛，不搬移檔案。
    pub favorites: bool,
}

impl Zone {
    pub fn folder(rect: Rect, folder: PathBuf) -> Self {
        Self {
            rect,
            folder,
            favorites: false,
        }
    }

    pub fn favorites(rect: Rect) -> Self {
        Self {
            rect,
            folder: PathBuf::new(),
            favorites: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Move,
    Copy,
    /// 只記下位置（加到最愛）。
    Link,
}

/// 放下的結果。
pub struct Dropped {
    pub paths: Vec<PathBuf>,
    pub folder: PathBuf,
    pub effect: Effect,
}

#[derive(Default)]
struct State {
    zones: Vec<Zone>,
    /// 目前拖曳中且可以放下的目標。
    target: Option<Rect>,
    /// 拖曳中的滑鼠位置，不論該處能不能放下。
    pointer: Option<Pos2>,
    drops: Vec<Dropped>,
}

static STATE: Mutex<State> = Mutex::new(State {
    zones: Vec::new(),
    target: None,
    pointer: None,
    drops: Vec::new(),
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 按住的修飾鍵，以 Windows 的名稱表示；macOS 為 Option（複製）與 Command（搬移）。
#[derive(Clone, Copy, Default)]
pub struct Keys {
    pub ctrl: bool,
    pub shift: bool,
}

/// 把 `sources` 放進 `folder` 應該搬移、複製還是不允許。
/// 同一磁碟預設搬移，不同磁碟預設複製；`keys` 可以指定複製或搬移。
fn decide(sources: &[PathBuf], folder: &Path, keys: Keys) -> Option<Effect> {
    // 不能放到自己或自己的子資料夾裡
    if sources.is_empty() || sources.iter().any(|s| folder.starts_with(s)) {
        return None;
    }
    if platform::is_trash(folder) {
        return Some(Effect::Move);
    }
    let moving = match (keys.ctrl, keys.shift) {
        (true, true) => return None,
        (true, false) => false,
        (false, true) => true,
        (false, false) => platform::same_volume(sources, folder),
    };
    // 搬到原本的位置等於沒有動作
    if moving && sources.iter().all(|s| s.parent() == Some(folder)) {
        return None;
    }
    Some(if moving { Effect::Move } else { Effect::Copy })
}

fn zone_at(zones: &[Zone], pos: Pos2) -> Option<&Zone> {
    zones.iter().rev().find(|z| z.rect.contains(pos))
}

pub fn set_zones(zones: Vec<Zone>) {
    state().zones = zones;
}

/// 拖曳移動中：回傳在 `pos` 放下的效果，並記住要標示的區域。
pub fn hover(pos: Pos2, sources: &[PathBuf], keys: Keys) -> Option<Effect> {
    let mut state = state();
    let result = zone_at(&state.zones, pos).and_then(|z| {
        let effect = if z.favorites {
            (!sources.is_empty()).then_some(Effect::Link)
        } else {
            decide(sources, &z.folder, keys)
        };
        Some((z.rect, effect?))
    });
    state.target = result.map(|(rect, _)| rect);
    state.pointer = Some(pos);
    result.map(|(_, effect)| effect)
}

pub fn leave() {
    let mut state = state();
    state.target = None;
    state.pointer = None;
}

/// 來源不允許這個操作：不標示區域，但拖曳仍在進行。
#[cfg_attr(windows, allow(dead_code))]
pub fn reject() {
    state().target = None;
}

/// 拖曳中的滑鼠位置。
pub fn pointer() -> Option<Pos2> {
    state().pointer
}

/// 拖曳停在同一個頁籤上多久才切換過去，路過時不會切換。
const SWITCH_DELAY: Duration = Duration::from_millis(300);

/// 拖曳停留在哪個頁籤上。
#[derive(Default)]
pub struct TabHover(Option<(u64, Instant)>);

impl TabHover {
    /// 每一幀回報拖曳所在的頁籤；停留夠久時回傳該切換過去的頁籤。
    pub fn update(&mut self, tab: Option<u64>, now: Instant) -> Option<u64> {
        let tab = tab.or_else(|| {
            self.0 = None;
            None
        })?;
        match self.0 {
            Some((id, since)) if id == tab => (now - since >= SWITCH_DELAY).then_some(tab),
            _ => {
                self.0 = Some((tab, now));
                None
            }
        }
    }
}

pub fn drop_at(pos: Pos2, sources: Vec<PathBuf>, keys: Keys) -> Option<Effect> {
    let effect = hover(pos, &sources, keys);
    let mut state = state();
    state.target = None;
    state.pointer = None;
    if let Some(effect) = effect
        && let Some(folder) = zone_at(&state.zones, pos).map(|z| z.folder.clone())
    {
        state.drops.push(Dropped {
            paths: sources,
            folder,
            effect,
        });
    }
    effect
}

pub fn highlight() -> Option<Rect> {
    state().target
}

pub fn take_drops() -> Vec<Dropped> {
    std::mem::take(&mut state().drops)
}

#[cfg(test)]
mod tests {
    use eframe::egui::{pos2, vec2};

    use super::*;

    fn path(text: &str) -> PathBuf {
        PathBuf::from(text)
    }

    const NONE: Keys = Keys {
        ctrl: false,
        shift: false,
    };
    const CTRL: Keys = Keys {
        ctrl: true,
        shift: false,
    };
    const SHIFT: Keys = Keys {
        ctrl: false,
        shift: true,
    };

    #[test]
    #[cfg(windows)]
    fn move_or_copy() {
        let files = [path(r"C:\a\f.txt")];
        assert_eq!(decide(&files, Path::new(r"C:\b"), NONE), Some(Effect::Move));
        assert_eq!(decide(&files, Path::new(r"D:\b"), NONE), Some(Effect::Copy));
        assert_eq!(decide(&files, Path::new(r"C:\b"), CTRL), Some(Effect::Copy));
        assert_eq!(
            decide(&files, Path::new(r"D:\b"), SHIFT),
            Some(Effect::Move)
        );
    }

    #[test]
    fn rejects_pointless_or_impossible_drops() {
        let folder = [path("root/dir")];
        assert_eq!(decide(&folder, Path::new("root/dir"), NONE), None);
        assert_eq!(decide(&folder, Path::new("root/dir/sub"), CTRL), None);
        // 搬到原處不允許，複製到原處（產生副本）可以
        assert_eq!(decide(&folder, Path::new("root"), SHIFT), None);
        assert_eq!(decide(&folder, Path::new("root"), CTRL), Some(Effect::Copy));
    }

    #[test]
    fn dropping_on_the_trash_always_moves() {
        for keys in [NONE, CTRL, SHIFT] {
            let effect = decide(&[path("root/a")], platform::trash_path(), keys);
            assert_eq!(effect, Some(Effect::Move));
        }
        assert_eq!(decide(&[], platform::trash_path(), NONE), None);
    }

    #[test]
    fn tab_switches_only_after_staying() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut hover = TabHover::default();
        assert_eq!(hover.update(Some(1), at(0)), None);
        assert_eq!(hover.update(Some(1), at(200)), None);
        // 換到另一個頁籤或離開後重新計時
        assert_eq!(hover.update(Some(2), at(250)), None);
        assert_eq!(hover.update(Some(2), at(500)), None);
        assert_eq!(hover.update(Some(2), at(550)), Some(2));
        assert_eq!(hover.update(None, at(600)), None);
        assert_eq!(hover.update(Some(2), at(900)), None);
    }

    #[test]
    fn topmost_zone_wins() {
        let zone = |size: f32, folder: &str| {
            Zone::folder(
                Rect::from_min_size(Pos2::ZERO, vec2(size, size)),
                path(folder),
            )
        };
        let zones = [zone(100.0, "pane"), zone(10.0, "row")];
        assert_eq!(zone_at(&zones, pos2(5.0, 5.0)).unwrap().folder, path("row"));
        assert_eq!(
            zone_at(&zones, pos2(50.0, 5.0)).unwrap().folder,
            path("pane")
        );
        assert!(zone_at(&zones, pos2(500.0, 5.0)).is_none());
    }
}
