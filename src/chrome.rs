//! 兼任視窗標題列的主工具列：尺寸、按鈕與圖示都和 FEditor 一致。
//!
//! - Windows：拿掉系統標題列後自繪（原生行為見 `platform/windows/frame.rs`）。
//! - Linux：同樣自繪，外觀與 GTK 程式一致：圓角、陰影，按鈕的圖示與位置依系統設定；
//!   視窗邊緣的縮放由 [`resize_edges`] 處理。
//! - macOS：系統標題列透明，工具列畫在它底下，左邊讓出紅黃綠按鈕
//!   （見 `platform/macos/title_bar.rs`）。

use std::sync::OnceLock;

use eframe::egui::{
    self, Color32, CornerRadius, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui,
    ViewportCommand, vec2,
};

use crate::i18n::{LangChoice, t};
use crate::platform;

/// 自繪視窗按鈕。
pub const CUSTOM: bool = cfg!(any(windows, target_os = "linux"));
/// 自繪視窗的圓角與陰影。
pub const ROUNDED: bool = cfg!(target_os = "linux");
/// 圓角的半徑，與 GTK 程式相同。
pub const WINDOW_RADIUS: f32 = 12.0;
/// 內容延伸到透明的系統標題列底下。
pub const TRANSPARENT: bool = cfg!(target_os = "macos");
/// 工具列兼任標題列。
pub const EXTENDED: bool = CUSTOM || TRANSPARENT;

/// 工具列按鈕的邊長。
pub const BUTTON_SIZE: f32 = 34.0;
pub const BUTTON_GAP: f32 = 4.0;
const ICON_SIZE: f32 = 18.0;
const APP_ICON_SIZE: f32 = 24.0;
const APP_ICON_MARGIN: f32 = 9.0;
const CAPTION_WIDTH: f32 = if ROUNDED { 37.0 } else { 40.0 };
/// 圓形按鈕的半徑、圖示邊長，以及離視窗邊緣多遠（不含按鈕自己的留白）。
const CAPTION_RADIUS: f32 = 12.0;
const CAPTION_ICON_SIZE: f32 = 16.0;
const CAPTION_MARGIN: f32 = 6.0;
/// 關閉鈕滑鼠移上去的底色（Windows 慣用的紅色）。
const CLOSE_HOVER: Color32 = Color32::from_rgb(232, 17, 35);

pub const BAR_HEIGHT: f32 = if CUSTOM {
    APP_ICON_SIZE + 2.0 * APP_ICON_MARGIN
} else {
    BUTTON_SIZE
};

/// 透明標題列時工具列上下的內縮。系統把紅黃綠按鈕的中線放在離視窗上緣 20 點，
/// 工具列按鈕要對齊同一條線。
pub const TRANSPARENT_MARGIN: f32 = 20.0 - BAR_HEIGHT / 2.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Tree,
    Preview,
    More,
    ThemeSystem,
    ThemeLight,
    ThemeDark,
    Language(LangChoice),
}

/// 工具列按鈕；`on` 為 true 時以選取色顯示。
pub fn button(ui: &mut Ui, icon: Icon, tip: &str, on: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(BUTTON_SIZE, BUTTON_SIZE), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact_selectable(&response, on);
        let highlighted = response.hovered() || response.has_focus() || on;
        let background = if highlighted {
            ui.painter().rect_filled(
                rect.shrink(1.0),
                CornerRadius::same(4),
                visuals.weak_bg_fill,
            );
            visuals.weak_bg_fill
        } else {
            ui.visuals().panel_fill
        };
        let area = Rect::from_center_size(rect.center(), vec2(ICON_SIZE, ICON_SIZE));
        draw(ui, icon, area, visuals.fg_stroke.color, background);
    }
    response.on_hover_text(tip)
}

/// 在按鈕右上角加一個小圓點，表示裡面有需要注意的事。
pub fn badge(ui: &Ui, button: Rect) {
    let center = button.right_top() + vec2(-7.0, 7.0);
    let color = ui.visuals().error_fg_color;
    ui.painter().circle_filled(center, 3.0, color);
}

/// 顏色圓點按鈕，`None` 畫成空心；`on` 為 true 時加上同色的細圈。
pub fn color_dot(ui: &mut Ui, color: Option<Color32>, tip: &str, on: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(20.0, 22.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, tip));
    if ui.is_rect_visible(rect) {
        if response.hovered() || response.has_focus() {
            let fill = ui.visuals().widgets.hovered.weak_bg_fill;
            ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
        }
        if let Some(color) = color {
            ui.painter().circle_filled(rect.center(), 5.0, color);
        } else {
            let stroke = Stroke::new(1.2, ui.visuals().text_color());
            ui.painter().circle_stroke(rect.center(), 4.4, stroke);
        }
        if on {
            let stroke = Stroke::new(1.0, color.unwrap_or(ui.visuals().text_color()));
            ui.painter().circle_stroke(rect.center(), 7.5, stroke);
        }
    }
    response.on_hover_text(tip)
}

/// 圖示畫在 16×16 的格子上再縮放。`background` 供需要「挖洞」的圖示使用。
fn draw(ui: &Ui, icon: Icon, rect: Rect, color: Color32, background: Color32) {
    let painter = ui.painter();
    let s = rect.width() / 16.0;
    let p = |x: f32, y: f32| -> Pos2 { rect.min + vec2(x * s, y * s) };
    let stroke = Stroke::new((0.9 * s).max(1.0), color);
    let line = |points: &[(f32, f32)]| {
        painter.add(Shape::line(
            points.iter().map(|&(x, y)| p(x, y)).collect(),
            stroke,
        ));
    };
    match icon {
        Icon::Tree => {
            // 有分頁耳朵的資料夾
            let outline = [
                (1.5, 13.5),
                (1.5, 3.0),
                (6.0, 3.0),
                (7.5, 5.0),
                (14.5, 5.0),
                (14.5, 13.5),
            ];
            painter.add(Shape::closed_line(
                outline.iter().map(|&(x, y)| p(x, y)).collect(),
                stroke,
            ));
        }
        Icon::Preview => {
            // 眼睛
            line(&[(1.2, 8.0), (4.2, 4.8), (8.0, 3.4), (11.8, 4.8), (14.8, 8.0)]);
            line(&[
                (1.2, 8.0),
                (4.2, 11.2),
                (8.0, 12.6),
                (11.8, 11.2),
                (14.8, 8.0),
            ]);
            painter.circle_stroke(p(8.0, 8.0), 2.4 * s, stroke);
        }
        Icon::More => {
            for x in [3.0, 8.0, 13.0] {
                painter.circle_filled(p(x, 8.0), 1.4 * s, color);
            }
        }
        Icon::ThemeSystem => {
            // 半黑半白的圓
            use std::f32::consts::{FRAC_PI_2, PI};
            let (center, radius) = (p(8.0, 8.0), 5.8 * s);
            let half = (0..=24)
                .map(|i| {
                    let a = FRAC_PI_2 + PI * (i as f32 / 24.0);
                    center + radius * vec2(a.cos(), a.sin())
                })
                .collect();
            painter.add(Shape::convex_polygon(half, color, Stroke::NONE));
            painter.circle_stroke(center, radius, stroke);
        }
        Icon::ThemeLight => {
            let center = p(8.0, 8.0);
            painter.circle_stroke(center, 2.9 * s, stroke);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                let d = vec2(a.cos(), a.sin());
                painter.line_segment([center + d * (4.7 * s), center + d * (6.6 * s)], stroke);
            }
        }
        Icon::ThemeDark => {
            // 大圓再用底色挖掉一個圓，留下彎月
            painter.circle_filled(p(7.6, 8.4), 5.6 * s, color);
            painter.circle_filled(p(10.6, 6.0), 4.7 * s, background);
        }
        Icon::Language(LangChoice::System) => {
            // 地球
            painter.circle_stroke(p(8.0, 8.0), 6.2 * s, stroke);
            line(&[(1.8, 8.0), (14.2, 8.0)]);
            let meridian: Vec<(f32, f32)> = (0..=24)
                .map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / 24.0;
                    (8.0 + 2.8 * a.cos(), 8.0 + 6.2 * a.sin())
                })
                .collect();
            line(&meridian);
            line(&[(3.1, 4.6), (12.9, 4.6)]);
            line(&[(3.1, 11.4), (12.9, 11.4)]);
        }
        Icon::Language(choice) => {
            let (text, size) = if choice == LangChoice::Chinese {
                ("中", 13.0)
            } else {
                ("En", 12.0)
            };
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                text,
                egui::FontId::proportional(size * s),
                color,
            );
        }
    }
}

/// 工具列最左邊的應用程式圖示。
pub fn app_icon(ui: &mut Ui) {
    let (slot, _) = ui.allocate_exact_size(vec2(APP_ICON_SIZE + 4.0, BAR_HEIGHT), Sense::hover());
    // 依實際像素數挑最接近的小圖，並放在整數像素的位置，才不會糊
    let ppp = ui.ctx().pixels_per_point();
    let wanted = (APP_ICON_SIZE * ppp).round();
    let (name, bytes): (&str, &[u8]) = if wanted <= 24.0 {
        ("app-icon-24", include_bytes!("../assets/icon-24.png"))
    } else if wanted <= 32.0 {
        ("app-icon-32", include_bytes!("../assets/icon-32.png"))
    } else {
        ("app-icon-48", include_bytes!("../assets/icon-48.png"))
    };
    let id = egui::Id::unique(name);
    let cached: Option<egui::TextureHandle> = ui.data(|d| d.get_temp(id));
    let texture = cached.or_else(|| {
        let icon = eframe::icon_data::from_png_bytes(bytes).ok()?;
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        );
        let texture = ui
            .ctx()
            .load_texture(name, image, egui::TextureOptions::LINEAR);
        ui.data_mut(|d| d.insert_temp(id, texture.clone()));
        Some(texture)
    });
    let Some(texture) = texture else {
        return;
    };
    let snap = |v: f32| (v * ppp).round() / ppp;
    let size = wanted / ppp;
    let min = Pos2::new(
        snap(slot.center().x - size / 2.0),
        snap(slot.center().y - size / 2.0),
    );
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    ui.painter().image(
        texture.id(),
        Rect::from_min_size(min, vec2(size, size)),
        uv,
        Color32::WHITE,
    );
}

/// 群組之間的分隔線。
pub fn separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, 30.0), Sense::hover());
    let color = ui.visuals().widgets.noninteractive.bg_stroke.color;
    ui.painter().vline(
        rect.center().x,
        rect.center().y - 8.0..=rect.center().y + 8.0,
        Stroke::new(1.0, color),
    );
}

fn is_maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// 最大化或全螢幕，四周沒有空間。
fn fills_screen(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        let viewport = i.viewport();
        viewport.maximized == Some(true) || viewport.fullscreen == Some(true)
    })
}

/// 視窗的圓角；佔滿螢幕時是方角。
pub fn window_corners(ctx: &egui::Context) -> CornerRadius {
    if ROUNDED && !fills_screen(ctx) {
        CornerRadius::same(WINDOW_RADIUS as u8)
    } else {
        CornerRadius::ZERO
    }
}

/// 整個視窗的底色與陰影。要在其他元件**之前**呼叫。
pub fn window_background(ui: &Ui) {
    let ctx = ui.ctx();
    platform::window_shadow(ctx, !fills_screen(ctx));
    ui.painter().rect_filled(
        ctx.content_rect(),
        window_corners(ctx),
        ui.visuals().panel_fill,
    );
}

/// 整條工具列可以拖曳視窗、雙按切換最大化（macOS 依系統設定）。要在工具列的其他元件**之前**呼叫。
pub fn drag_area(ui: &mut Ui, rect: Rect) {
    let response = ui.interact(
        rect,
        ui.make_persistent_id("window_drag"),
        Sense::click_and_drag(),
    );
    let ctx = ui.ctx();
    if response.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if response.double_clicked() && !platform::title_bar_double_clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized(ctx)));
    }
}

/// Linux 沒有系統標題列也就沒有縮放邊框：在視窗四周放一圈看不見的區域，按下去請視窗管理員開始縮放
/// （X11 與 Wayland 都能用），並畫一圈細框。最大化與全螢幕時不需要。
pub fn resize_edges(ctx: &egui::Context) {
    use egui::{CursorIcon, ResizeDirection as Dir};
    const EDGE: f32 = 5.0;
    const CORNER: f32 = 2.0 * EDGE;
    if !cfg!(target_os = "linux") || fills_screen(ctx) {
        return;
    }
    let rect = ctx.content_rect();
    let (left, right) = (rect.left(), rect.right());
    let (top, bottom) = (rect.top(), rect.bottom());
    let zone = |x0: f32, y0: f32, x1: f32, y1: f32| {
        Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1))
    };
    let (x0, x1) = (left + CORNER, right - CORNER);
    let (y0, y1) = (top + CORNER, bottom - CORNER);
    let zones = [
        (
            zone(x0, top, x1, top + EDGE),
            Dir::North,
            CursorIcon::ResizeNorth,
        ),
        (
            zone(x0, bottom - EDGE, x1, bottom),
            Dir::South,
            CursorIcon::ResizeSouth,
        ),
        (
            zone(left, y0, left + EDGE, y1),
            Dir::West,
            CursorIcon::ResizeWest,
        ),
        (
            zone(right - EDGE, y0, right, y1),
            Dir::East,
            CursorIcon::ResizeEast,
        ),
        (
            zone(left, top, x0, y0),
            Dir::NorthWest,
            CursorIcon::ResizeNorthWest,
        ),
        (
            zone(x1, top, right, y0),
            Dir::NorthEast,
            CursorIcon::ResizeNorthEast,
        ),
        (
            zone(left, y1, x0, bottom),
            Dir::SouthWest,
            CursorIcon::ResizeSouthWest,
        ),
        (
            zone(x1, y1, right, bottom),
            Dir::SouthEast,
            CursorIcon::ResizeSouthEast,
        ),
    ];
    egui::Area::new(egui::Id::unique("window-resize"))
        .order(egui::Order::Foreground)
        .fixed_pos(rect.min)
        .show(ctx, |ui| {
            let color = ui.visuals().widgets.noninteractive.bg_stroke.color;
            let border = Stroke::new(1.0, color);
            ui.painter()
                .rect_stroke(rect, window_corners(ctx), border, StrokeKind::Inside);
            for (i, (zone, direction, cursor)) in zones.into_iter().enumerate() {
                let id = ui.make_persistent_id(("window-resize", i));
                let response = ui.interact(zone, id, Sense::drag());
                if response.hovered() || response.dragged() {
                    ctx.set_cursor_icon(cursor);
                }
                if response.drag_started_by(egui::PointerButton::Primary) {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
                }
            }
        });
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Caption {
    Minimize,
    Maximize,
    Restore,
    Close,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Left,
    Right,
}

/// 左右兩邊各有哪些按鈕，由左至右。格式是 GNOME 的 `close:minimize,maximize`，
/// 不認得的名稱略過。
fn parse_layout(layout: &str) -> [Vec<Caption>; 2] {
    let (left, right) = layout.split_once(':').unwrap_or((layout, ""));
    [left, right].map(|side| {
        side.split(',')
            .filter_map(|name| match name.trim() {
                "minimize" => Some(Caption::Minimize),
                "maximize" => Some(Caption::Maximize),
                "close" => Some(Caption::Close),
                _ => None,
            })
            .collect()
    })
}

fn caption_layout(side: Side) -> &'static [Caption] {
    static LAYOUT: OnceLock<[Vec<Caption>; 2]> = OnceLock::new();
    let layout = LAYOUT.get_or_init(|| {
        let system = platform::button_layout();
        parse_layout(system.as_deref().unwrap_or(":minimize,maximize,close"))
    });
    &layout[side as usize]
}

/// 視窗按鈕，以及和工具列其他按鈕之間的分隔線。右邊的要放在由右往左排的版面裡。
pub fn caption_buttons(ui: &mut Ui, side: Side) {
    let buttons = caption_layout(side);
    if buttons.is_empty() {
        return;
    }
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        if ROUNDED {
            ui.add_space(CAPTION_MARGIN);
        }
        for i in 0..buttons.len() {
            let index = match side {
                Side::Left => i,
                Side::Right => buttons.len() - 1 - i,
            };
            window_button(ui, buttons[index]);
        }
    });
    separator(ui);
}

fn window_button(ui: &mut Ui, button: Caption) {
    let maximized = is_maximized(ui.ctx());
    let (kind, tip, command) = match button {
        Caption::Close => (button, t("關閉視窗"), ViewportCommand::Close),
        Caption::Minimize => (button, t("最小化視窗"), ViewportCommand::Minimized(true)),
        Caption::Maximize | Caption::Restore if maximized => (
            Caption::Restore,
            t("還原視窗"),
            ViewportCommand::Maximized(false),
        ),
        Caption::Maximize | Caption::Restore => (
            Caption::Maximize,
            t("最大化視窗"),
            ViewportCommand::Maximized(true),
        ),
    };
    if caption_button(ui, kind, tip) {
        ui.ctx().send_viewport_cmd(command);
    }
}

fn caption_button(ui: &mut Ui, kind: Caption, tip: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(CAPTION_WIDTH, BAR_HEIGHT), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    let visuals = ui.style().interact(&response);
    // 最大化鈕的滑鼠訊息由系統接手（貼齊版面選單），懸停要問原生那邊
    let native_hover = matches!(kind, Caption::Maximize | Caption::Restore) && {
        platform::set_max_button(rect, ui.ctx().pixels_per_point());
        platform::max_button_hovered()
    };
    if ROUNDED {
        round_caption(ui, kind, rect.center(), &response);
        return response.on_hover_text(tip).clicked();
    }
    let hot = response.hovered() || response.is_pointer_button_down_on() || native_hover;
    let close_hot = kind == Caption::Close && hot;
    if hot {
        let fill = if close_hot {
            CLOSE_HOVER
        } else {
            visuals.weak_bg_fill
        };
        ui.painter().rect_filled(rect, CornerRadius::ZERO, fill);
    }
    let color = if close_hot {
        Color32::WHITE
    } else {
        visuals.fg_stroke.color
    };
    caption_glyph(ui, kind, rect.center(), Stroke::new(1.0, color));
    response.on_hover_text(tip).clicked()
}

/// GTK 程式樣式的圓形按鈕。
fn round_caption(ui: &Ui, kind: Caption, center: Pos2, response: &Response) {
    let color = ui.visuals().widgets.inactive.fg_stroke.color;
    let strength = if response.is_pointer_button_down_on() {
        0.3
    } else if response.hovered() {
        0.18
    } else {
        0.1
    };
    let painter = ui.painter();
    painter.circle_filled(center, CAPTION_RADIUS, color.gamma_multiply(strength));
    let Some(icon) = theme_caption_icon(ui.ctx(), kind) else {
        return caption_glyph(ui, kind, center, Stroke::new(1.0, color));
    };
    let ppp = ui.ctx().pixels_per_point();
    let snap = |v: f32| ((v - CAPTION_ICON_SIZE / 2.0) * ppp).round() / ppp;
    let min = Pos2::new(snap(center.x), snap(center.y));
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    let rect = Rect::from_min_size(min, icon.resolution_vec2() / ppp);
    painter.image(icon.id(), rect, uv, color);
}

/// 系統主題的圖示，依實際像素數繪製；沒有時回傳 `None`。
fn theme_caption_icon(ctx: &egui::Context, kind: Caption) -> Option<egui::TextureHandle> {
    let name = match kind {
        Caption::Minimize => "window-minimize",
        Caption::Maximize => "window-maximize",
        Caption::Restore => "window-restore",
        Caption::Close => "window-close",
    };
    let size = (CAPTION_ICON_SIZE * ctx.pixels_per_point()).round() as usize;
    let id = egui::Id::unique((name, size));
    if let Some(cached) = ctx.data(|d| d.get_temp::<Option<egui::TextureHandle>>(id)) {
        return cached;
    }
    let texture = platform::caption_icon(name, size).map(|(width, height, pixels)| {
        let image = egui::ColorImage::from_rgba_unmultiplied([width, height], &pixels);
        ctx.load_texture(name, image, egui::TextureOptions::LINEAR)
    });
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    texture
}

fn caption_glyph(ui: &Ui, kind: Caption, c: Pos2, stroke: Stroke) {
    let c = Pos2::new(c.x.round() + 0.5, c.y.round() + 0.5);
    let p = |dx: f32, dy: f32| Pos2::new(c.x + dx, c.y + dy);
    let painter = ui.painter();
    let square = |rect: Rect| {
        painter.rect_stroke(rect, CornerRadius::ZERO, stroke, StrokeKind::Middle);
    };
    match kind {
        Caption::Minimize => {
            painter.line_segment([p(-5.0, 0.0), p(5.0, 0.0)], stroke);
        }
        Caption::Maximize => square(Rect::from_center_size(c, vec2(10.0, 10.0))),
        Caption::Restore => {
            square(Rect::from_min_max(p(-5.0, -3.0), p(3.0, 5.0)));
            painter.line(
                vec![
                    p(-3.0, -3.0),
                    p(-3.0, -5.0),
                    p(5.0, -5.0),
                    p(5.0, 3.0),
                    p(3.0, 3.0),
                ],
                stroke,
            );
        }
        Caption::Close => {
            painter.line_segment([p(-5.0, -5.0), p(5.0, 5.0)], stroke);
            painter.line_segment([p(-5.0, 5.0), p(5.0, -5.0)], stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_layout_follows_the_system() {
        use Caption::{Close, Maximize, Minimize};
        let none: Vec<Caption> = Vec::new();
        let layout = parse_layout(":minimize,maximize,close");
        assert_eq!(layout, [none.clone(), vec![Minimize, Maximize, Close]]);
        let layout = parse_layout("close,minimize:appmenu");
        assert_eq!(layout, [vec![Close, Minimize], none.clone()]);
        assert_eq!(parse_layout("appmenu:close"), [none.clone(), vec![Close]]);
        assert_eq!(parse_layout(""), [none.clone(), none]);
    }
}
