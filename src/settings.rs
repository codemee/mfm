//! `⋯` 按鈕展開的設定面板：介面語言、外觀、語法上色配色。

use std::path::PathBuf;

use eframe::egui::{self, ThemePreference, Ui};
use serde::{Deserialize, Serialize};

use crate::chrome::{self, BUTTON_SIZE, Icon};
use crate::feditor::{self, scheme};
use crate::i18n::{self, LangChoice, fill, t};
use crate::platform;

#[derive(Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::System => t("跟隨系統"),
            Self::Light => t("淺色"),
            Self::Dark => t("深色"),
        }
    }
}

#[derive(Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub language: LangChoice,
    pub appearance: Appearance,
    /// 語法上色的配色名稱；空字串表示預設。
    pub light_scheme: String,
    pub dark_scheme: String,
    /// 改用 FEditor 設定檔裡選的配色。
    pub share_feditor: bool,
    /// 是否在應用程式選單裡，以系統上的檔案為準；`None` 表示這個系統不需要。
    #[serde(skip)]
    pub app_menu: Option<bool>,
    /// 系統是否用 mfm 開啟資料夾，以系統的設定為準；`None` 表示不支援。
    #[serde(skip)]
    pub folder_default: Option<bool>,
}

/// 目前生效的配色清單與選擇。
pub struct Choice {
    pub schemes: Vec<scheme::Scheme>,
    light: String,
    dark: String,
    pub shared: bool,
}

impl Choice {
    pub fn name(&self, dark: bool) -> &str {
        if dark { &self.dark } else { &self.light }
    }

    pub fn scheme(&self, dark: bool) -> &scheme::Scheme {
        scheme::pick(&self.schemes, dark, self.name(dark))
    }

    /// 使用者有沒有指定這個明暗的配色（深色一律用配色）。
    pub fn applies(&self, dark: bool) -> bool {
        dark || self.shared || !self.light.is_empty()
    }
}

impl Prefs {
    /// 以系統狀態為準、不寫進設定檔的欄位改用 `from` 的。
    pub fn with_system_state(self, from: &Self) -> Self {
        Self {
            app_menu: from.app_menu,
            folder_default: from.folder_default,
            ..self
        }
    }

    /// 把 `base` 到 `mine` 改過的項目套用到 `self`。
    pub fn merge(&mut self, base: &Self, mine: &Self) {
        fn pick<T: PartialEq + Clone>(disk: &mut T, base: &T, mine: &T) {
            if mine != base {
                disk.clone_from(mine);
            }
        }
        pick(&mut self.language, &base.language, &mine.language);
        pick(&mut self.appearance, &base.appearance, &mine.appearance);
        pick(
            &mut self.light_scheme,
            &base.light_scheme,
            &mine.light_scheme,
        );
        pick(&mut self.dark_scheme, &base.dark_scheme, &mine.dark_scheme);
        pick(
            &mut self.share_feditor,
            &base.share_feditor,
            &mine.share_feditor,
        );
    }

    pub fn colors(&self) -> Choice {
        match self.share_feditor.then(feditor::colors).flatten() {
            Some(c) => Choice {
                schemes: feditor::feditor_schemes(),
                light: c.light_scheme,
                dark: c.dark_scheme,
                shared: true,
            },
            None => Choice {
                schemes: feditor::schemes(),
                light: self.light_scheme.clone(),
                dark: self.dark_scheme.clone(),
                shared: false,
            },
        }
    }

    /// 無法載入的自訂配色檔與語法檔（重讀檔案，不要每一幀呼叫）。
    pub fn problems(&self) -> Vec<String> {
        feditor::problems(self.colors().shared)
    }

    /// 套用語言、外觀與配色。
    pub fn apply(&self, ctx: &egui::Context) {
        let colors = self.colors();
        let light = colors.applies(false).then(|| colors.scheme(false));
        crate::theme::apply(ctx, light, colors.scheme(true));
        i18n::apply(self.language);
        ctx.set_theme(match self.appearance {
            Appearance::System => ThemePreference::System,
            Appearance::Light => ThemePreference::Light,
            Appearance::Dark => ThemePreference::Dark,
        });
    }
}

/// 面板最下方顯示的程式名稱與版本。
const VERSION: &str = concat!("mfm v", env!("CARGO_PKG_VERSION"));

/// 錯誤清單最高多少，超過就捲動。
const PROBLEMS_HEIGHT: f32 = 160.0;

/// 無法載入的自訂檔案與原因；太多時可以捲動。
fn problem_list(ui: &mut Ui, problems: &[String]) {
    if problems.is_empty() {
        return;
    }
    ui.add_space(4.0);
    // 面板的寬度由上面的內容決定，長訊息在這個寬度內換行
    let width = ui.min_rect().width();
    egui::ScrollArea::vertical()
        .id_salt("settings-problems")
        .max_width(width)
        .max_height(PROBLEMS_HEIGHT)
        // 面板只給上一幀的高度，不指定的話清單會被壓矮
        .min_scrolled_height(PROBLEMS_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for problem in problems {
                let text = egui::RichText::new(problem).color(ui.visuals().error_fg_color);
                ui.add(egui::Label::new(text).wrap());
            }
        });
}

fn open_folder(folder: Option<PathBuf>) {
    if let Some(folder) = folder
        && std::fs::create_dir_all(&folder).is_ok()
    {
        platform::open(&folder);
    }
}

fn group_title(ui: &mut Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .strong()
            .color(ui.visuals().weak_text_color()),
    );
    ui.add_space(2.0);
}

/// 表單的一列：左邊標籤、右邊控制項，高度一律和圖示按鈕相同。
fn form_row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(BUTTON_SIZE);
        ui.label(label);
    });
    ui.horizontal(|ui| {
        ui.set_min_height(BUTTON_SIZE);
        add(ui);
    });
    ui.end_row();
}

fn grid(ui: &mut Ui, id: &str, rows: impl FnOnce(&mut Ui)) {
    egui::Grid::new(id)
        .num_columns(2)
        .min_col_width(96.0)
        .spacing([14.0, 4.0])
        .show(ui, rows);
}

fn panel(ui: &mut Ui, prefs: &mut Prefs, problems: &[String]) {
    ui.set_min_width(330.0);
    group_title(ui, t("介面"));
    grid(ui, "settings-ui", |ui| {
        form_row(ui, t("介面語言"), |ui| {
            let (current, next) = (prefs.language, prefs.language.next());
            let tip = fill(
                "介面語言：{current}（點擊切換為「{next}」）",
                &[
                    ("current", current.label().into()),
                    ("next", next.label().into()),
                ],
            );
            if chrome::button(ui, Icon::Language(current), &tip, false).clicked() {
                prefs.language = next;
            }
            ui.label(current.label());
        });
        form_row(ui, t("外觀"), |ui| {
            let (current, next) = (prefs.appearance, prefs.appearance.next());
            let tip = fill(
                "外觀：{current}（點擊切換為「{next}」）",
                &[
                    ("current", current.label().into()),
                    ("next", next.label().into()),
                ],
            );
            let icon = match current {
                Appearance::System => Icon::ThemeSystem,
                Appearance::Light => Icon::ThemeLight,
                Appearance::Dark => Icon::ThemeDark,
            };
            if chrome::button(ui, icon, &tip, false).clicked() {
                prefs.appearance = next;
            }
            ui.label(current.label());
        });
        if let Some(on) = &mut prefs.app_menu {
            form_row(ui, t("桌面整合"), |ui| {
                ui.checkbox(on, t("加入應用程式選單")).on_hover_text(t(
                    "在應用程式選單與 Dock 顯示 mfm 的圖示；搬動執行檔後，下次啟動會自動更新",
                ));
            });
        }
        if let Some(on) = &mut prefs.folder_default {
            // 上一列已經有標題時不重複
            let label = if prefs.app_menu.is_some() {
                ""
            } else {
                t("桌面整合")
            };
            form_row(ui, label, |ui| {
                let tip = if cfg!(target_os = "macos") {
                    t(
                        "其他程式的「在 Finder 中顯示」改由 mfm 顯示；直接開啟資料夾仍使用 Finder。取消勾選就還原",
                    )
                } else if cfg!(windows) {
                    t("從桌面、其他程式或 Win+E 開啟資料夾時改用 mfm；取消勾選就還原")
                } else {
                    t("從其他程式開啟資料夾時改用 mfm；取消勾選就還原")
                };
                ui.checkbox(on, folder_default_label()).on_hover_text(tip);
            });
        }
    });
    ui.separator();
    group_title(ui, t("配色"));
    let colors = prefs.colors();
    grid(ui, "settings-schemes", |ui| {
        for dark in [false, true] {
            let label = if dark {
                t("深色配色")
            } else {
                t("淺色配色")
            };
            form_row(ui, label, |ui| {
                let current = colors.scheme(dark).name.clone();
                let mut picked = None;
                ui.add_enabled_ui(!colors.shared, |ui| {
                    egui::ComboBox::from_id_salt(("scheme", dark))
                        .width(190.0)
                        .selected_text(scheme::display_name(&current))
                        .show_ui(ui, |ui| {
                            for s in scheme::names_for(&colors.schemes, dark) {
                                let name = scheme::display_name(&s.name);
                                if ui.selectable_label(s.name == current, name).clicked() {
                                    picked = Some(s.name.clone());
                                }
                            }
                        });
                });
                if let Some(name) = picked {
                    if dark {
                        prefs.dark_scheme = name;
                    } else {
                        prefs.light_scheme = name;
                    }
                }
            });
        }
        if feditor::colors().is_some() {
            form_row(ui, "", |ui| {
                ui.checkbox(&mut prefs.share_feditor, t("沿用 FEditor 的配色"));
            });
        }
        form_row(ui, "", |ui| {
            if ui.button(t("配色資料夾")).clicked() {
                open_folder(crate::config::dir().map(|d| d.join("themes")));
            }
            if ui.button(t("語法資料夾")).clicked() {
                open_folder(crate::config::dir().map(|d| d.join("syntax")));
            }
        });
    });
    problem_list(ui, problems);
    ui.separator();
    ui.weak(VERSION);
}

/// 在設定按鈕下方顯示面板。回傳 `false` 表示該關閉了（點到外面）。
/// 不用 egui 的 Popup：它和下拉選單共用「同時只開一個」的狀態，一打開下拉面板就被關掉。
pub fn show(
    ctx: &egui::Context,
    anchor: egui::Rect,
    prefs: &mut Prefs,
    problems: &[String],
) -> bool {
    // 畫面開始時就記下下拉選單是否開著：點選項會讓它在這一幀關閉
    let dropdown_open = egui::Popup::is_any_open(ctx);
    let shown = egui::Area::new(egui::Id::unique("settings-area"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(egui::pos2(anchor.right(), anchor.bottom() + 4.0))
        .constrain(true)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| panel(ui, prefs, problems));
        });
    let rect = shown.response.rect;
    let clicked_outside = ctx.input(|i| {
        i.pointer.any_click()
            && i.pointer
                .interact_pos()
                .is_some_and(|p| !rect.contains(p) && !anchor.contains(p))
    });
    dropdown_open || !clicked_outside
}

/// macOS 只能接手「在 Finder 中顯示」。
fn folder_default_label() -> &'static str {
    if cfg!(target_os = "macos") {
        t("「在 Finder 中顯示」改用 mfm")
    } else {
        t("用 mfm 開啟資料夾")
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};

    use super::*;

    /// 開啟面板後點 `at`，回傳設定與面板是否仍開著。
    fn click(at: Pos2) -> (Prefs, bool) {
        let ctx = egui::Context::default();
        Prefs::default().apply(&ctx);
        let anchor = Rect::from_min_size(pos2(600.0, 4.0), vec2(34.0, 34.0));
        let mut prefs = Prefs::default();
        let mut open = true;
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let frames = [
            vec![],
            vec![],
            vec![Event::PointerMoved(at), button(true)],
            vec![button(false)],
        ];
        for events in frames {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                open &= show(ui.ctx(), anchor, &mut prefs, &[]);
            });
            output.textures_delta.clear();
        }
        (prefs, open)
    }

    #[test]
    fn app_menu_is_offered_only_where_needed() {
        let label = t("加入應用程式選單");
        for app_menu in [None, Some(false), Some(true)] {
            let prefs = Prefs {
                app_menu,
                ..Default::default()
            };
            let (panel, texts) = painted_with(prefs, &[]);
            let found = texts.iter().find(|(t, _)| t == label);
            assert_eq!(found.is_some(), app_menu.is_some());
            assert!(found.is_none_or(|(_, rect)| panel.contains_rect(*rect)));
        }
    }

    #[test]
    fn folder_default_is_offered_only_where_supported() {
        for folder_default in [None, Some(false), Some(true)] {
            let prefs = Prefs {
                folder_default,
                ..Default::default()
            };
            let (panel, texts) = painted_with(prefs, &[]);
            let found = texts
                .iter()
                .find(|(text, _)| text == folder_default_label());
            assert_eq!(found.is_some(), folder_default.is_some());
            assert!(found.is_none_or(|(_, rect)| panel.contains_rect(*rect)));
        }
    }

    /// 畫出面板，回傳它的範圍與完整看得到的文字（含位置）。
    fn painted(problems: &[String]) -> (Rect, Vec<(String, Rect)>) {
        painted_with(Prefs::default(), problems)
    }

    fn painted_with(mut prefs: Prefs, problems: &[String]) -> (Rect, Vec<(String, Rect)>) {
        let ctx = egui::Context::default();
        Prefs::default().apply(&ctx);
        let anchor = Rect::from_min_size(pos2(600.0, 4.0), vec2(34.0, 34.0));
        let mut texts = Vec::new();
        for _ in 0..3 {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                show(ui.ctx(), anchor, &mut prefs, problems);
            });
            output.textures_delta.clear();
            texts = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => {
                        let rect = t.visual_bounding_rect();
                        // 被捲動區截掉的不算看得到
                        let visible = s.clip_rect.expand(1.0).contains_rect(rect);
                        visible.then(|| (t.galley.text().to_owned(), rect))
                    }
                    _ => None,
                })
                .collect();
        }
        let id = egui::Id::unique("settings-area");
        (ctx.memory(|m| m.area_rect(id)).unwrap(), texts)
    }

    #[test]
    fn problems_are_listed_inside_the_panel() {
        let reason = "很長的原因".repeat(10);
        let problems = ["a", "b", "c"].map(|n| format!("配色檔 {n}.conf 有誤：{reason}"));
        let (before, _) = painted(&[]);
        let (after, texts) = painted(&problems);
        for problem in &problems {
            let (_, rect) = texts.iter().find(|(t, _)| t == problem).unwrap();
            assert!(after.contains_rect(*rect), "{after:?} {rect:?}");
        }
        assert_eq!(before.width(), after.width(), "長訊息要換行，不能撐寬面板");
    }

    #[test]
    fn version_is_shown_at_the_bottom() {
        for problems in [vec![], vec!["配色檔 a.conf 有誤".to_owned()]] {
            let (panel, texts) = painted(&problems);
            let (_, version) = texts.iter().find(|(t, _)| t == VERSION).unwrap();
            assert!(panel.contains_rect(*version), "{panel:?} {version:?}");
            let last = texts.iter().map(|(_, r)| r.top()).fold(0.0, f32::max);
            assert_eq!(version.top(), last, "版本要在最下方");
        }
    }

    #[test]
    fn panel_buttons_and_closing() {
        // 由上往下掃過按鈕那一欄，找得到語言與外觀兩顆按鈕
        let (mut language, mut appearance) = (false, false);
        for step in 0..60 {
            for x in [400.0, 420.0, 440.0] {
                let (prefs, _) = click(pos2(x, 50.0 + step as f32 * 3.0));
                language |= prefs.language == LangChoice::Chinese;
                appearance |= prefs.appearance == Appearance::Light;
            }
        }
        assert!(language && appearance, "語言 {language}、外觀 {appearance}");
        assert!(!click(pos2(20.0, 500.0)).1, "點面板外應關閉");
        assert!(click(pos2(617.0, 20.0)).1, "點設定鈕本身由工具列處理");
    }
}
