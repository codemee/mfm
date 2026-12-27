pub mod details;
pub mod grid;
pub mod marquee;
pub mod pathbar;
pub mod trash;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};

use crate::fs::{self, Entry};
use crate::platform;
use crate::tab::Tab;

/// 畫面上的操作結果，繪製結束後由 `App` 處理。
pub enum Action {
    Open(PathBuf),
    /// 作用中頁籤切換到這個資料夾。
    Navigate(PathBuf),
    AddFavorite(PathBuf),
    /// 退出 USB 磁碟。
    Eject(PathBuf),
    /// 顯示某個資料夾的系統右鍵功能表（快速存取的釘選等）。
    SystemMenu(PathBuf),
    TogglePreview,
    /// 切換到項目所在的資料夾並選取它。
    Locate(PathBuf),
    OpenInNewTab(PathBuf),
    /// 開始拖曳該頁籤選取的項目。
    StartDrag(u64),
    Rename {
        tab: u64,
        path: PathBuf,
        name: String,
    },
    /// 還原或刪除資源回收筒裡的項目。
    Trash(trash::Command),
    Menu {
        tab: u64,
        /// `true` 為資料夾空白處，`false` 為目前選取的項目。
        background: bool,
    },
}

/// 清單列與圖示格共用的滑鼠操作。`on_handle` 表示按在圖示或名稱上，
/// 這時拖曳是搬檔案；否則回傳 `true`，由呼叫端開始框選。
#[allow(clippy::too_many_arguments)]
pub fn item_input(
    response: &egui::Response,
    tab: &mut Tab,
    visible: &[usize],
    index: usize,
    modifiers: egui::Modifiers,
    selected: bool,
    on_handle: bool,
    actions: &mut Vec<Action>,
) -> bool {
    let entry = &tab.entries[index];
    let (path, is_dir) = (entry.path.clone(), entry.is_dir);
    if tab.is_trash() {
        return trash::item_input(
            response, tab, visible, index, modifiers, selected, on_handle, actions,
        );
    }
    if response.drag_started_by(egui::PointerButton::Primary) {
        if !on_handle && !selected {
            return true;
        }
        if !selected {
            tab.click(visible, index, false, false);
        }
        actions.push(Action::StartDrag(tab.id));
    } else if response.double_clicked() {
        actions.push(if is_dir && modifiers.command {
            Action::OpenInNewTab(path)
        } else {
            Action::Open(path)
        });
    } else if response.clicked() {
        tab.click(visible, index, modifiers.command, modifiers.shift);
    } else if response.middle_clicked() && is_dir {
        actions.push(Action::OpenInNewTab(path));
    } else if response.secondary_clicked() {
        // 右鍵點在未選取的項目上時，改為只選它
        if !selected {
            tab.click(visible, index, false, false);
        }
        actions.push(Action::Menu {
            tab: tab.id,
            background: false,
        });
    }
    false
}

/// 點在資料夾空白處。
pub fn background_input(response: &egui::Response, tab: &mut Tab, actions: &mut Vec<Action>) {
    if tab.is_trash() {
        trash::background_input(response, tab, actions);
    } else if response.clicked() {
        tab.selected.clear();
    } else if response.secondary_clicked() {
        tab.selected.clear();
        actions.push(Action::Menu {
            tab: tab.id,
            background: true,
        });
    }
}

/// 把 RGBA 像素上傳成貼圖。
pub fn texture(
    ctx: &egui::Context,
    (w, h, mut pixels): (usize, usize, Vec<u8>),
) -> Option<TextureHandle> {
    crate::thumbs::break_up_transparency(w, &mut pixels);
    let image = ColorImage::from_rgba_unmultiplied([w, h], &pixels);
    Some(ctx.load_texture("file-icon", image, TextureOptions::LINEAR))
}

/// 系統圖示的貼圖快取，以副檔名為鍵。
#[derive(Default)]
pub struct Icons {
    map: HashMap<(bool, String), Option<TextureHandle>>,
}

impl Icons {
    /// 一般資料夾圖示。
    pub fn folder(&mut self, ctx: &egui::Context) -> Option<TextureHandle> {
        self.map
            .entry((true, String::new()))
            .or_insert_with(|| texture(ctx, platform::file_icon(Path::new("folder"), true)?))
            .clone()
    }

    pub fn get(&mut self, ctx: &egui::Context, entry: &Entry) -> Option<TextureHandle> {
        self.map
            .entry((entry.is_dir, fs::extension(entry)))
            .or_insert_with(|| texture(ctx, platform::file_icon(&entry.path, entry.is_dir)?))
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

    use super::*;
    use crate::tab::View;
    use crate::thumbs::Thumbs;

    struct Harness {
        ctx: egui::Context,
        tab: Tab,
        icons: Icons,
        thumbs: Thumbs,
    }

    impl Harness {
        fn new(view: View) -> Self {
            let mut tab = Tab::new(PathBuf::from("root"));
            tab.view = view;
            tab.entries = (0..5)
                .map(|i| Entry {
                    name: format!("f{i}.txt"),
                    path: PathBuf::from(format!("root/f{i}.txt")),
                    is_dir: false,
                    size: 1,
                    modified: None,
                    hidden: false,
                    trashed: None,
                })
                .collect();
            let mut harness = Self {
                ctx: egui::Context::default(),
                tab,
                icons: Icons::default(),
                thumbs: Thumbs::default(),
            };
            // 和程式一樣的樣式（例如文字不可反白，否則會擋住列的點擊）
            crate::settings::Prefs::default().apply(&harness.ctx);
            // 前兩幀讓版面定下來
            harness.frame(Vec::new());
            harness.frame(Vec::new());
            harness
        }

        fn frame(&mut self, events: Vec<Event>) -> Vec<Action> {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0))),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let none = Default::default();
            let mut output = self.ctx.run_ui(input, |ui| {
                let mut zones = Vec::new();
                match self.tab.view {
                    View::Details => details::show(
                        ui,
                        &mut self.tab,
                        false,
                        &none,
                        &mut self.icons,
                        &mut actions,
                        &mut zones,
                    ),
                    View::Grid | View::Large => grid::show(
                        ui,
                        &mut self.tab,
                        false,
                        &none,
                        &mut self.icons,
                        &mut self.thumbs,
                        &mut actions,
                        &mut zones,
                    ),
                }
            });
            // 測試不上傳貼圖
            output.textures_delta.clear();
            actions
        }

        fn button(&mut self, pos: Pos2, pressed: bool) -> Vec<Action> {
            self.frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ])
        }

        /// 按住從 `from` 拖到 `to` 再放開，回傳過程中的動作。
        fn drag(&mut self, from: Pos2, to: Pos2) -> Vec<Action> {
            let mut actions = self.button(from, true);
            for step in 1..=4 {
                let pos = from + (to - from) * (step as f32 / 4.0);
                actions.extend(self.frame(vec![Event::PointerMoved(pos)]));
            }
            actions.extend(self.button(to, false));
            actions
        }

        fn selected(&self) -> Vec<String> {
            self.tab
                .selection()
                .iter()
                .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        }
    }

    /// 詳細清單第 `row` 列（從 0 起）中央的高度。
    fn row_y(row: usize) -> f32 {
        24.0 + 4.0 + row as f32 * 28.0 + 12.0
    }

    #[test]
    fn details_click_and_marquee() {
        let mut h = Harness::new(View::Details);
        // 在名稱上點一下
        h.button(pos2(30.0, row_y(1)), true);
        h.button(pos2(30.0, row_y(1)), false);
        assert_eq!(h.selected(), ["f1.txt"]);
        h.button(pos2(30.0, row_y(4)), true);
        h.button(pos2(30.0, row_y(4)), false);
        // 從未選取列的空白處往下拉：框選，不是搬檔案
        let actions = h.drag(pos2(200.0, row_y(1)), pos2(220.0, row_y(3)));
        assert!(!actions.iter().any(|a| matches!(a, Action::StartDrag(_))));
        assert_eq!(h.selected(), ["f1.txt", "f2.txt", "f3.txt"]);
        // 從清單下方的空白往上拉
        h.drag(pos2(200.0, 380.0), pos2(150.0, row_y(4)));
        assert_eq!(h.selected(), ["f4.txt"]);
        // 從名稱拖曳是搬檔案
        let actions = h.drag(pos2(30.0, row_y(0)), pos2(80.0, row_y(2)));
        assert!(actions.iter().any(|a| matches!(a, Action::StartDrag(_))));
        assert_eq!(h.selected(), ["f0.txt"]);
    }

    /// 資源回收筒裡的項目可以選取，但不能開啟或搬走。
    #[test]
    fn trash_items_only_get_selected() {
        let mut h = Harness::new(View::Details);
        h.tab.path = platform::trash_path().to_path_buf();
        for entry in &mut h.tab.entries {
            entry.trashed = Some(fs::Origin(Some(PathBuf::from("原處/a.txt"))));
        }
        h.frame(Vec::new());
        let name = pos2(30.0, row_y(1));
        let mut actions = Vec::new();
        for _ in 0..2 {
            actions.extend(h.button(name, true));
            actions.extend(h.button(name, false));
        }
        assert_eq!(h.selected(), ["f1.txt"]);
        actions.extend(h.drag(name, pos2(80.0, row_y(3))));
        assert!(actions.is_empty());
        let trash::Command::Restore(items) = trash::restore(&h.tab) else {
            panic!();
        };
        assert_eq!(items, [("root/f1.txt".into(), "原處/a.txt".into())]);
    }

    /// 詳細清單各條分隔線的水平位置。
    fn dividers(h: &Harness) -> [f32; 4] {
        std::array::from_fn(|i| {
            let id = egui::Id::unique(("details-divider", h.tab.id, i));
            let rect = h.ctx.read_response(id).unwrap().rect;
            // 最後一條只往左擴張
            if i == 3 {
                rect.right()
            } else {
                rect.center().x
            }
        })
    }

    #[test]
    fn details_dividers_follow_pointer() {
        for i in 0..4 {
            let mut h = Harness::new(View::Details);
            let before = dividers(&h);
            // 按的位置偏離線 2 點，拖曳後仍保持同樣的偏移
            let from = pos2(before[i] - 2.0, row_y(1));
            h.button(from, true);
            for step in 1..=6 {
                let moved = -5.0 * step as f32;
                h.frame(vec![Event::PointerMoved(from + vec2(moved, 0.0))]);
                // 滑鼠停住時欄寬不能繼續變
                for _ in 0..5 {
                    h.frame(Vec::new());
                }
                // 超過拖曳門檻後才開始移動
                if step >= 3 {
                    let now = dividers(&h);
                    for (j, (now, before)) in now.into_iter().zip(before).enumerate() {
                        let expected = if j < i { before } else { before + moved };
                        assert!((now - expected).abs() <= 1.0, "{i} {j} {now} {expected}");
                    }
                }
            }
            h.button(from + vec2(-30.0, 0.0), false);
            assert!(h.selected().is_empty());
        }
    }

    #[test]
    fn details_divider_double_click_fits_content() {
        let mut h = Harness::new(View::Details);
        let before = dividers(&h);
        let pos = pos2(before[0], row_y(1));
        for _ in 0..2 {
            h.button(pos, true);
            h.button(pos, false);
        }
        // `read_response` 讀到的是前一幀的位置，多跑一幀
        h.frame(Vec::new());
        h.frame(Vec::new());
        let after = dividers(&h);
        assert!(after[0] < before[0] - 50.0, "{after:?} {before:?}");
        assert!((after[1] - after[0] - (before[1] - before[0])).abs() <= 1.0);
    }

    #[test]
    fn grid_marquee() {
        let mut h = Harness::new(View::Grid);
        // 600 寬可放 5 欄，從下方空白框住前兩個
        h.drag(pos2(210.0, 300.0), pos2(20.0, 60.0));
        assert_eq!(h.selected(), ["f0.txt", "f1.txt"]);
        // 從縮圖拖曳是搬檔案
        let actions = h.drag(pos2(56.0, 46.0), pos2(300.0, 200.0));
        assert!(actions.iter().any(|a| matches!(a, Action::StartDrag(_))));
    }
}
