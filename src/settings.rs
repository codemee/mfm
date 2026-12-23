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

fn panel(ui: &mut Ui, prefs: &mut Prefs) {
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
}

/// 在設定按鈕下方顯示面板。回傳 `false` 表示該關閉了（點到外面）。
/// 不用 egui 的 Popup：它和下拉選單共用「同時只開一個」的狀態，一打開下拉面板就被關掉。
pub fn show(ctx: &egui::Context, anchor: egui::Rect, prefs: &mut Prefs) -> bool {
    // 畫面開始時就記下下拉選單是否開著：點選項會讓它在這一幀關閉
    let dropdown_open = egui::Popup::is_any_open(ctx);
    let shown = egui::Area::new(egui::Id::unique("settings-area"))
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(egui::pos2(anchor.right(), anchor.bottom() + 4.0))
        .constrain(true)
        .show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| panel(ui, prefs));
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
                open &= show(ui.ctx(), anchor, &mut prefs);
            });
            output.textures_delta.clear();
        }
        (prefs, open)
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
