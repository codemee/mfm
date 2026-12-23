//! 扁平簡潔的淺色／深色主題（跟隨系統），以及工具列的線條圖示。

use eframe::egui::{self, Color32, CornerRadius, Pos2, Sense, Stroke, Theme, Ui, vec2};

pub fn apply(ctx: &egui::Context) {
    for theme in [Theme::Light, Theme::Dark] {
        ctx.style_mut_of(theme, |style| {
            let dark = theme == Theme::Dark;
            let gray = |light: u8, night: u8| Color32::from_gray(if dark { night } else { light });
            let accent = if dark {
                Color32::from_rgb(52, 84, 128)
            } else {
                Color32::from_rgb(206, 228, 252)
            };
            let v = &mut style.visuals;
            v.panel_fill = gray(250, 30);
            v.window_fill = gray(253, 36);
            v.extreme_bg_color = gray(255, 24);
            v.faint_bg_color = gray(245, 36);
            v.selection.bg_fill = accent;
            v.selection.stroke = Stroke::new(1.0, gray(20, 240));
            v.popup_shadow = egui::Shadow::NONE;
            v.window_shadow = egui::Shadow::NONE;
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
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, gray(228, 52));
            v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            v.widgets.hovered.weak_bg_fill = gray(234, 52);
            v.widgets.active.weak_bg_fill = gray(222, 64);
            style.spacing.item_spacing = vec2(6.0, 4.0);
            style.spacing.button_padding = vec2(6.0, 3.0);
            style.interaction.selectable_labels = false;
        });
    }
}

#[derive(Clone, Copy)]
pub enum Icon {
    Back,
    Forward,
    Up,
    Refresh,
    Search,
    Close,
    Sidebar,
    View,
    Preview,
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
            Icon::Close => vec![
                vec![(6.0, 6.0), (18.0, 18.0)],
                vec![(18.0, 6.0), (6.0, 18.0)],
            ],
            Icon::View => [(4.0, 4.0), (13.0, 4.0), (4.0, 13.0), (13.0, 13.0)]
                .into_iter()
                .map(|(x, y)| {
                    vec![
                        (x, y),
                        (x + 7.0, y),
                        (x + 7.0, y + 7.0),
                        (x, y + 7.0),
                        (x, y),
                    ]
                })
                .collect(),
            Icon::Preview => vec![
                vec![
                    (3.0, 4.0),
                    (21.0, 4.0),
                    (21.0, 20.0),
                    (3.0, 20.0),
                    (3.0, 4.0),
                ],
                vec![(15.0, 4.0), (15.0, 20.0)],
            ],
            Icon::Sidebar => vec![
                vec![
                    (3.0, 4.0),
                    (21.0, 4.0),
                    (21.0, 20.0),
                    (3.0, 20.0),
                    (3.0, 4.0),
                ],
                vec![(9.0, 4.0), (9.0, 20.0)],
            ],
        }
    }
}

pub fn icon_button(ui: &mut Ui, icon: Icon, enabled: bool, tooltip: &str) -> bool {
    icon_response(ui, icon, enabled, tooltip).clicked() && enabled
}

/// 需要在按鈕上掛選單時使用。
pub fn icon_response(ui: &mut Ui, icon: Icon, enabled: bool, tooltip: &str) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), sense);
    let visuals = ui.visuals();
    if enabled && response.hovered() {
        ui.painter().rect_filled(
            rect,
            CornerRadius::same(5),
            visuals.widgets.hovered.weak_bg_fill,
        );
    }
    let color = if enabled {
        visuals.text_color()
    } else {
        visuals.weak_text_color().gamma_multiply(0.5)
    };
    let origin = rect.center() - vec2(8.0, 8.0);
    for line in icon.lines() {
        let points: Vec<Pos2> = line
            .into_iter()
            .map(|(x, y)| origin + vec2(x, y) * (16.0 / 24.0))
            .collect();
        ui.painter()
            .add(egui::Shape::line(points, Stroke::new(1.4, color)));
    }
    response.on_hover_text(tooltip)
}
