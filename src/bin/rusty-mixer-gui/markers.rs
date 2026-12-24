//! Markers: named places to find again, on the timeline and in songs.

use eframe::egui::{self, Color32, CornerRadius, PointerButton, Rect, Sense, Stroke, UiBuilder, pos2, vec2};

use crate::{edit::Marker, look};

/// How tall the strip they're on is.
pub const LANE: f32 = 20.0;

/// Where markers are drawn.
pub struct Lane<'a> {
    pub area: Rect,
    /// What they mark: each has a line down through this.
    pub below: Rect,
    pub x_of: &'a dyn Fn(f64) -> f32,
    /// How far along a point is, as `at` counts it.
    pub per_point: f64,
    pub time: &'a dyn Fn(f64) -> String,
}

/// Adds a marker, and returns its name, or `None` if there's one there.
pub fn drop_at(markers: &mut Vec<Marker>, id: u64, at: f64) -> Option<String> {
    if markers.iter().any(|m| (m.at - at).abs() < 0.05) {
        return None;
    }
    let name = (1..).map(|n| format!("Marker {n}")).find(|name| markers.iter().all(|m| m.name != *name))?;
    markers.push(Marker { id, at, name: name.clone() });
    markers.sort_by(|a, b| a.at.total_cmp(&b.at));
    Some(name)
}

/// Click one to go to it, drag to move it, double-click to rename it. Returns
/// where to go. `naming` is the one being renamed, and whether that's only
/// just begun.
pub fn show(ui: &mut egui::Ui, lane: &Lane, markers: &mut Vec<Marker>, naming: &mut Option<(u64, bool)>) -> Option<f64> {
    let mut ui = ui.new_child(UiBuilder::new().id_salt("markers").max_rect(lane.area));
    let below = ui.painter().with_clip_rect(lane.below.intersect(ui.clip_rect()));
    ui.set_clip_rect(lane.area.intersect(ui.clip_rect()));
    let (mut remove, mut go) = (None, None);
    for i in 0..markers.len() {
        let next = markers.get(i + 1).map(|n| (lane.x_of)(n.at));
        let m = &mut markers[i];
        let x = (lane.x_of)(m.at);
        below.vline(x, lane.below.y_range(), Stroke::new(1.0, look::MARKER.gamma_multiply(0.7)));
        if let Some((id, begun)) = naming.filter(|(id, _)| *id == m.id) {
            let left = x.min(lane.area.right() - 150.0);
            let field = egui::TextEdit::singleline(&mut m.name).id_salt("marker name").font(look::bold(11.5)).margin(vec2(5.0, 1.0));
            let response = ui.put(Rect::from_min_size(pos2(left, lane.area.top()), vec2(150.0, LANE - 1.0)), field);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Marker name"));
            if begun {
                response.request_focus();
                *naming = Some((id, false));
            } else if !response.has_focus() {
                *naming = None;
            }
            continue;
        }
        // As much of the name as fits before the next one.
        let text = ui.painter().layout_no_wrap(m.name.clone(), look::bold(11.5), Color32::BLACK);
        let room = next.map_or(f32::INFINITY, |n| n - x - 2.0);
        let tag = Rect::from_min_size(pos2(x, lane.area.top() + 1.0), vec2((text.size().x + 12.0).min(room).max(8.0), LANE - 3.0));
        if !tag.intersects(lane.area) {
            continue;
        }
        let response = ui.interact(tag, ui.scope_id().with(m.id), Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &m.name));
        let color = if response.hovered() || response.dragged() { look::MARKER.lerp_to_gamma(Color32::WHITE, 0.3) } else { look::MARKER };
        ui.painter().rect_filled(tag, CornerRadius { nw: 0, ne: 4, sw: 0, se: 4 }, color);
        ui.painter_at(tag).galley(pos2(tag.left() + 6.0, tag.center().y - text.size().y / 2.0), text, Color32::BLACK);
        if response.double_clicked() {
            *naming = Some((m.id, true));
        } else if response.clicked() {
            go = Some(m.at);
        }
        if response.dragged_by(PointerButton::Primary) {
            m.at = (m.at + f64::from(response.drag_delta().x) * lane.per_point).max(0.0);
        }
        response.context_menu(|ui| {
            if ui.button("Rename").clicked() {
                *naming = Some((m.id, true));
            }
            if ui.button("Delete this marker").clicked() {
                remove = Some(m.id);
            }
        });
        if !response.dragged() {
            response.on_hover_text(format!("{}, at {}. Double-click to rename, right-click to delete", m.name, (lane.time)(m.at)));
        }
    }
    markers.retain(|m| Some(m.id) != remove);
    // Only once nothing's being dragged, as their order says which is which.
    if !ui.input(|i| i.pointer.any_down()) {
        markers.sort_by(|a, b| a.at.total_cmp(&b.at));
    }
    go
}
