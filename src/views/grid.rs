//! 圖示（縮圖）檢視，只繪製看得到的列。

use std::collections::HashSet;
use std::path::PathBuf;

use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Rect, Sense, TextStyle, Ui, pos2,
    scroll_area::{DragScroll, ScrollSource},
    vec2,
};

use super::{Action, Icons, background_input, details, item_input};
use crate::dnd::Zone;
use crate::tab::Tab;
use crate::thumbs::Thumbs;

const CELL: egui::Vec2 = vec2(112.0, 132.0);
const THUMB: f32 = 84.0;

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    tab: &mut Tab,
    show_hidden: bool,
    cut: &HashSet<PathBuf>,
    icons: &mut Icons,
    thumbs: &mut Thumbs,
    actions: &mut Vec<Action>,
    zones: &mut Vec<Zone>,
) {
    let visible = tab.visible(show_hidden);
    let modifiers = ui.input(|i| i.modifiers);
    let area = ui.available_rect_before_wrap();
    let background = ui.interact(
        area,
        ui.scope_id().with(("background", tab.id)),
        Sense::click(),
    );
    let columns = ((area.width() / CELL.x) as usize).max(1);
    tab.columns = columns;
    let rows = visible.len().div_ceil(columns);
    let cursor_row = tab
        .scroll_to_cursor
        .then(|| {
            let cursor = tab.cursor.as_ref()?;
            let at = visible
                .iter()
                .position(|&i| &tab.entries[i].path == cursor)?;
            Some(at / columns)
        })
        .flatten();
    if cursor_row.is_some() || !tab.is_loading() {
        tab.scroll_to_cursor = false;
    }
    let pixels = (THUMB * ui.ctx().pixels_per_point()).round() as usize;

    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    egui::ScrollArea::vertical()
        .id_salt(("grid", tab.id))
        .auto_shrink(false)
        // 拖曳是用來搬檔案，不捲動
        .scroll_source(ScrollSource {
            drag: DragScroll::Never,
            ..ScrollSource::ALL
        })
        .show_rows(ui, CELL.y, rows, |ui, range| {
            let origin = ui.cursor().min;
            if let Some(row) = cursor_row {
                let top = origin.y + (row as f32 - range.start as f32) * CELL.y;
                ui.scroll_to_rect(Rect::from_min_size(pos2(origin.x, top), CELL), None);
            }
            let clip = area.intersect(ui.clip_rect());
            for (line, row) in range.enumerate() {
                for column in 0..columns {
                    let Some(&index) = visible.get(row * columns + column) else {
                        break;
                    };
                    let rect = Rect::from_min_size(
                        origin + vec2(column as f32 * CELL.x, line as f32 * CELL.y),
                        CELL,
                    )
                    .shrink(3.0);
                    let entry = tab.entries[index].clone();
                    let selected = tab.selected.contains(&entry.path);
                    let response = ui.interact(
                        rect,
                        ui.scope_id().with(("cell", &entry.path)),
                        Sense::click_and_drag(),
                    );
                    if entry.is_dir {
                        zones.push(Zone {
                            rect: rect.intersect(clip),
                            folder: entry.path.clone(),
                        });
                    }

                    let visuals = ui.visuals();
                    if selected {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(6),
                            visuals.selection.bg_fill,
                        );
                    } else if response.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            CornerRadius::same(6),
                            visuals.widgets.hovered.weak_bg_fill,
                        );
                    }
                    let faded = entry.hidden || cut.contains(&entry.path);
                    let tint = Color32::WHITE.gamma_multiply(if faded { 0.45 } else { 1.0 });
                    let frame = Rect::from_center_size(
                        pos2(rect.center().x, rect.min.y + 4.0 + THUMB / 2.0),
                        vec2(THUMB, THUMB),
                    );
                    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    if let Some(texture) = thumbs.get(ui.ctx(), &entry.path, entry.modified, pixels)
                    {
                        // 保持長寬比置中；比框小的圖不放大
                        let size = texture.resolution_vec2() / ui.ctx().pixels_per_point();
                        let size = size * (THUMB / size.x.max(size.y)).min(1.0);
                        let place = Rect::from_center_size(frame.center(), size);
                        ui.painter().image(texture.id(), place, uv, tint);
                    } else if let Some(icon) = icons.get(ui.ctx(), &entry) {
                        let place = Rect::from_center_size(frame.center(), vec2(40.0, 40.0));
                        ui.painter().image(icon.id(), place, uv, tint);
                    }

                    let label = Rect::from_min_max(
                        pos2(rect.min.x + 3.0, frame.max.y + 3.0),
                        pos2(rect.max.x - 3.0, rect.max.y),
                    );
                    if tab.renaming.as_ref().is_some_and(|r| r.path == entry.path) {
                        ui.scope_builder(egui::UiBuilder::new().max_rect(label), |ui| {
                            details::rename_editor(ui, tab, &entry, actions);
                        });
                    } else {
                        let color = if faded {
                            ui.visuals().weak_text_color()
                        } else {
                            ui.visuals().text_color()
                        };
                        let mut job = LayoutJob::simple(
                            entry.name.clone(),
                            TextStyle::Body.resolve(ui.style()),
                            color,
                            label.width(),
                        );
                        job.halign = Align::Center;
                        job.wrap = TextWrapping {
                            max_width: label.width(),
                            max_rows: 2,
                            break_anywhere: true,
                            ..Default::default()
                        };
                        let galley = ui.painter().layout_job(job);
                        ui.painter()
                            .galley(pos2(label.center().x, label.min.y), galley, color);
                    }

                    item_input(
                        &response, tab, &visible, index, modifiers, selected, actions,
                    );
                    response.on_hover_text(&entry.name);
                }
            }
        });
    background_input(&background, tab, actions);
}
