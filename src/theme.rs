//! 扁平簡潔的淺色／深色主題，以及路徑列的線條圖示。

use eframe::egui::{self, Color32, CornerRadius, Pos2, Sense, Stroke, Theme, Ui, Visuals, vec2};

use crate::feditor::scheme::{Role, Scheme};

/// 套用主題。淺色沒有指定配色時用 mfm 原本的扁平淺灰；深色一律由配色決定（預設 EVA）。
pub fn apply(ctx: &egui::Context, light: Option<&Scheme>, dark: &Scheme) {
    for (theme, scheme) in [(Theme::Light, light), (Theme::Dark, Some(dark))] {
        ctx.style_mut_of(theme, |style| {
            style.visuals = match scheme {
                Some(scheme) => visuals_for(scheme),
                None => default_light(),
            };
            flatten(&mut style.visuals);
            style.spacing.item_spacing = vec2(6.0, 4.0);
            style.spacing.button_padding = vec2(6.0, 3.0);
            style.interaction.selectable_labels = false;
            // 捲到底就停住，不回彈；慣性捲動保留
            style.spacing.scroll.kinetic.rubber_band = false;
        });
    }
    ctx.request_repaint();
}

/// mfm 的強調色放在 `hyperlink_color`。
fn default_light() -> Visuals {
    let gray = Color32::from_gray;
    let mut v = Visuals::light();
    v.panel_fill = gray(250);
    v.window_fill = gray(253);
    v.extreme_bg_color = gray(255);
    v.faint_bg_color = gray(245);
    v.selection.bg_fill = Color32::from_rgb(206, 228, 252);
    v.selection.stroke = Stroke::new(1.0, gray(20));
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, gray(228));
    v.widgets.hovered.weak_bg_fill = gray(234);
    v.widgets.active.weak_bg_fill = gray(222);
    v
}

/// 配色轉成 egui 的顏色（對應方式和 FEditor 相同）。
fn visuals_for(s: &Scheme) -> Visuals {
    use Role::*;
    let mut v = if s.dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.panel_fill = s.get(PanelBg);
    v.window_fill = s.get(PopupBg);
    v.window_stroke.color = s.get(Line);
    v.extreme_bg_color = s.get(EditorBg);
    v.faint_bg_color = s.get(FaintBg);
    v.hyperlink_color = s.get(Accent);
    v.warn_fg_color = s.get(Warning);
    v.error_fg_color = s.get(Error);
    v.weak_text_color = Some(s.get(TextWeak));
    v.selection.bg_fill = s.get(Selection);
    v.selection.stroke.color = s.get(Accent);
    v.text_cursor.stroke.color = s.get(Cursor);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = s.get(PanelBg);
    w.noninteractive.weak_bg_fill = s.get(PanelBg);
    w.noninteractive.bg_stroke = Stroke::new(1.0, s.get(Line));
    w.noninteractive.fg_stroke.color = s.get(Text);
    w.inactive.bg_fill = s.get(Button);
    w.inactive.fg_stroke.color = s.get(Text);
    w.hovered.bg_fill = s.get(ButtonHover);
    w.hovered.weak_bg_fill = s.get(ButtonHover);
    w.hovered.fg_stroke.color = s.get(TextStrong);
    w.active.bg_fill = s.get(ButtonActive);
    w.active.weak_bg_fill = s.get(ButtonActive);
    w.active.fg_stroke.color = s.get(TextStrong);
    w.open.bg_fill = s.get(ButtonHover);
    w.open.weak_bg_fill = s.get(ButtonHover);
    w.open.fg_stroke.color = s.get(TextStrong);
    v
}

/// 扁平外觀：圓角、不畫外框與陰影。
fn flatten(v: &mut Visuals) {
    v.popup_shadow = egui::Shadow::NONE;
    v.window_shadow = egui::Shadow::NONE;
    let line = v.widgets.noninteractive.bg_stroke;
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(5);
        w.bg_stroke = Stroke::NONE;
        w.expansion = 0.0;
    }
    v.widgets.noninteractive.bg_stroke = line;
    v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
}
#[derive(Clone, Copy)]
pub enum Icon {
    Back,
    Forward,
    Up,
    Refresh,
    Search,
    /// 包含子資料夾。
    Subfolders,
    Close,
    View,
    Copy,
    Save,
    Eject,
}

fn rectangle(x: f32, y: f32, w: f32, h: f32) -> Vec<(f32, f32)> {
    vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]
}

impl Icon {
    /// 以 24×24 座標描述的折線。
    fn lines(self) -> Vec<Vec<(f32, f32)>> {
        match self {
            Icon::Back => vec![
                vec![(12.0, 19.0), (5.0, 12.0), (12.0, 5.0)],
                vec![(19.0, 12.0), (5.0, 12.0)],
            ],
            Icon::Forward => vec![
                vec![(12.0, 5.0), (19.0, 12.0), (12.0, 19.0)],
                vec![(5.0, 12.0), (19.0, 12.0)],
            ],
            Icon::Up => vec![
                vec![(5.0, 12.0), (12.0, 5.0), (19.0, 12.0)],
                vec![(12.0, 19.0), (12.0, 5.0)],
            ],
            Icon::Refresh => {
                let arc = (0..=20)
                    .map(|i| {
                        let a = (i as f32 * 15.0).to_radians();
                        (12.0 + 8.0 * a.cos(), 12.0 + 8.0 * a.sin())
                    })
                    .collect();
                vec![arc, vec![(20.0, 4.0), (20.0, 9.0), (15.0, 9.0)]]
            }
            Icon::Search => {
                let circle = (0..=24)
                    .map(|i| {
                        let a = (i as f32 * 15.0).to_radians();
                        (11.0 + 7.0 * a.cos(), 11.0 + 7.0 * a.sin())
                    })
                    .collect();
                vec![circle, vec![(16.0, 16.0), (21.0, 21.0)]]
            }
            Icon::Subfolders => vec![
                vec![(5.0, 3.0), (5.0, 18.0), (11.0, 18.0)],
                vec![(5.0, 8.0), (11.0, 8.0)],
                rectangle(11.0, 4.5, 10.0, 7.0),
                rectangle(11.0, 14.5, 10.0, 7.0),
            ],
            Icon::Close => vec![
                vec![(6.0, 6.0), (18.0, 18.0)],
                vec![(18.0, 6.0), (6.0, 18.0)],
            ],
            Icon::View => [(4.0, 4.0), (13.0, 4.0), (4.0, 13.0), (13.0, 13.0)]
                .into_iter()
                .map(|(x, y)| rectangle(x, y, 7.0, 7.0))
                .collect(),
            // 和 FEditor 相同：後面一張只露出上緣與右緣，前面一張完整
            Icon::Copy => vec![
                vec![
                    (8.25, 6.0),
                    (8.25, 3.75),
                    (20.25, 3.75),
                    (20.25, 15.75),
                    (18.0, 15.75),
                ],
                vec![
                    (3.75, 8.25),
                    (15.75, 8.25),
                    (15.75, 20.25),
                    (3.75, 20.25),
                    (3.75, 8.25),
                ],
            ],
            // 和 FEditor 相同：向下的箭頭落進托盤
            Icon::Save => vec![
                vec![(12.0, 3.75), (12.0, 14.7)],
                vec![(7.2, 10.2), (12.0, 15.0), (16.8, 10.2)],
                vec![(4.2, 15.75), (4.2, 19.8), (19.8, 19.8), (19.8, 15.75)],
            ],
            Icon::Eject => vec![
                vec![
                    (12.0, 5.0),
                    (19.5, 14.0),
                    (4.5, 14.0),
                    (12.0, 5.0),
                    (19.5, 14.0),
                ],
                vec![(4.5, 19.0), (19.5, 19.0)],
            ],
        }
    }
}

pub fn icon_button(ui: &mut Ui, icon: Icon, enabled: bool, tooltip: &str) -> bool {
    icon_response(ui, icon, enabled, tooltip).clicked() && enabled
}

/// 需要在按鈕上掛選單時使用。
pub fn icon_response(ui: &mut Ui, icon: Icon, enabled: bool, tooltip: &str) -> egui::Response {
    sized_icon(ui, icon, enabled, false, tooltip, 24.0, 16.0)
}

/// 可以開關的按鈕，`on` 時加上底色。
pub fn icon_toggle(ui: &mut Ui, icon: Icon, on: bool, tooltip: &str) -> egui::Response {
    sized_icon(ui, icon, true, on, tooltip, 24.0, 16.0)
}

/// 緊湊版（預覽內容上的浮動按鈕），尺寸比照 FEditor。
pub fn small_icon_button(ui: &mut Ui, icon: Icon, tooltip: &str) -> egui::Response {
    sized_icon(ui, icon, true, false, tooltip, 22.0, 14.0)
}

fn sized_icon(
    ui: &mut Ui,
    icon: Icon,
    enabled: bool,
    on: bool,
    tooltip: &str,
    size: f32,
    glyph: f32,
) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), sense);
    let visuals = ui.visuals();
    let fill = if on {
        Some(visuals.selection.bg_fill)
    } else {
        (enabled && response.hovered()).then_some(visuals.widgets.hovered.weak_bg_fill)
    };
    if let Some(fill) = fill {
        ui.painter().rect_filled(rect, CornerRadius::same(5), fill);
    }
    let color = if enabled {
        visuals.text_color()
    } else {
        visuals.weak_text_color().gamma_multiply(0.5)
    };
    paint_icon(ui, icon, rect.center(), glyph, color);
    response.on_hover_text(tooltip)
}

/// 只畫圖示，位置與滑鼠操作由呼叫端處理。
pub fn paint_icon(ui: &Ui, icon: Icon, center: Pos2, glyph: f32, color: Color32) {
    let origin = center - vec2(glyph, glyph) / 2.0;
    for line in icon.lines() {
        let points: Vec<Pos2> = line
            .into_iter()
            .map(|(x, y)| origin + vec2(x, y) * (glyph / 24.0))
            .collect();
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(1.4, color)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feditor::scheme;

    #[test]
    fn scrolling_never_rubber_bands() {
        let ctx = egui::Context::default();
        let before = ctx.style_of(Theme::Light).spacing.scroll.kinetic;
        let schemes = scheme::combined(&[]);
        apply(&ctx, None, scheme::pick(&schemes, true, ""));
        for theme in [Theme::Light, Theme::Dark] {
            let kinetic = ctx.style_of(theme).spacing.scroll.kinetic;
            assert!(!kinetic.rubber_band);
            // 慣性捲動沿用 egui 的設定
            assert_eq!(kinetic.decay_time, before.decay_time);
        }
    }
}
