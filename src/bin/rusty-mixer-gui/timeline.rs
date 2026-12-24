//! The timeline: tracks of clips, to arrange with the mouse.

use eframe::egui::{self, Align2, Color32, CornerRadius, CursorIcon, FontId, PointerButton, Pos2, Rect, Response, Sense, Stroke, StrokeKind, UiBuilder, Vec2, pos2, vec2};
use rusty_mixer::make::clock;

use crate::{
    desk::{Command, Desk, Drag, Grab, Marking, Source, Tool},
    edit::{self, Clip, Mark},
    look, markers, panels,
    project::Loaded,
};

const ROW: f32 = 66.0;
const RULER: f32 = 26.0;
/// The width of the tracks' names and controls.
const HEAD: f32 = 176.0;
const BAR: f32 = 12.0;
const HEADER: f32 = 17.0;
/// How near a clip's end to grab to trim it.
const EDGE: f32 = 8.0;
/// How near an edge pulls, in points.
const PULL: f32 = 8.0;
pub const ZOOM: (f32, f32) = (0.5, 60.0);

/// Where things are on screen.
#[derive(Clone, Copy)]
struct Place {
    body: Rect,
    scroll: Vec2,
    zoom: f32,
}

impl Place {
    fn x(&self, beat: f64) -> f32 {
        self.body.left() + (beat * f64::from(self.zoom)) as f32 - self.scroll.x
    }

    fn beat(&self, x: f32) -> f64 {
        f64::from(x - self.body.left() + self.scroll.x) / f64::from(self.zoom)
    }

    fn y(&self, track: f32) -> f32 {
        self.body.top() + track * ROW - self.scroll.y
    }

    fn track(&self, y: f32) -> f64 {
        f64::from((y - self.body.top() + self.scroll.y) / ROW)
    }

    fn clip(&self, at: f64, end: f64, track: f32) -> Rect {
        let (left, right) = (self.x(at), self.x(end));
        Rect::from_x_y_ranges(left..=(right - 1.0).max(left + 2.0), self.y(track) + 2.0..=self.y(track + 1.0) - 2.0)
    }
}

impl Desk {
    pub fn timeline(&mut self, ui: &mut egui::Ui) {
        let all = ui.available_rect_before_wrap();
        ui.allocate_rect(all, Sense::hover());
        let ruler = Rect::from_min_max(pos2(all.left() + HEAD, all.top()), pos2(all.right(), all.top() + RULER));
        let tall = if self.project.edit.markers.is_empty() { 0.0 } else { markers::LANE };
        let lane = Rect::from_min_size(ruler.left_bottom(), vec2(ruler.width(), tall));
        let body = Rect::from_min_max(lane.left_bottom(), pos2(all.right(), all.bottom() - BAR));
        self.view = body.size();
        self.scroll_and_zoom(ui, all, body);
        if ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(all) {
            self.on_top = false;
        }
        let place = Place { body, scroll: self.scroll, zoom: self.zoom };

        self.draw_rows(ui, all, ruler, &place);
        self.back(ui, &place);
        self.clips(ui, &place);
        self.marks(ui, ruler, &place);
        self.dropping(ui, &place);
        self.markers(ui, lane, &place);
        self.ruler(ui, ruler, &place);
        self.heads(ui, Rect::from_min_max(pos2(all.left(), body.top()), pos2(body.left(), body.bottom())), &place);
        self.scroll_bar(ui, Rect::from_min_max(pos2(body.left(), body.bottom()), all.max));
    }

    /// How many beats across there is to scroll over.
    fn extent(&self) -> f32 {
        (self.end() as f32 + 32.0).max(self.view.x * 0.5 / self.zoom)
    }

    fn scroll_and_zoom(&mut self, ui: &mut egui::Ui, all: Rect, body: Rect) {
        if let Some(p) = ui.input(|i| i.pointer.hover_pos()).filter(|p| all.contains(*p) && ui.rect_contains_pointer(all)) {
            let (zoom, wheel) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta()));
            if zoom != 1.0 {
                self.zoom_by(zoom, (p.x - body.left()).max(0.0));
            } else {
                // The wheel goes along, unless there are tracks out of sight.
                let tall = (self.project.edit.tracks.len() + 1) as f32 * ROW > body.height();
                let along = if tall { wheel.x } else { wheel.x + wheel.y };
                self.scroll -= vec2(along, if tall { wheel.y } else { 0.0 });
            }
        }
        let most = vec2(self.extent() * self.zoom - body.width(), (self.project.edit.tracks.len() + 1) as f32 * ROW - body.height());
        self.scroll = self.scroll.clamp(Vec2::ZERO, most.max(Vec2::ZERO));
    }

    /// Zooms, keeping what's `across` the view where it is.
    pub fn zoom_by(&mut self, factor: f32, across: f32) {
        let old = self.zoom;
        self.zoom = (old * factor).clamp(ZOOM.0, ZOOM.1);
        self.scroll.x = ((self.scroll.x + across) * self.zoom / old - across).max(0.0);
    }

    pub fn zoom_to_fit(&mut self) {
        self.zoom = (self.view.x / (self.end() as f32 * 1.03).max(16.0)).clamp(ZOOM.0, ZOOM.1);
        self.scroll.x = 0.0;
    }

    fn draw_rows(&self, ui: &egui::Ui, all: Rect, ruler: Rect, place: &Place) {
        ui.painter().rect_filled(all, 0.0, look::BACK);
        ui.painter().rect_filled(Rect::from_min_max(all.min, place.body.min), 0.0, look::PANEL);
        let painter = ui.painter_at(place.body);
        for i in 0..self.project.edit.tracks.len() {
            let row = Rect::from_x_y_ranges(place.body.x_range(), place.y(i as f32)..=place.y(i as f32 + 1.0) - 1.0);
            painter.rect_filled(row, 0.0, Color32::from_rgb(25, 28, 34));
        }
        // Lines as close as leaves room for their times.
        let step = self.lines();
        let from = (place.beat(ruler.left()) as usize / step) * step;
        for beat in (from..).step_by(step).take_while(|b| place.x(*b as f64) < ruler.right()) {
            painter.vline(place.x(beat as f64), place.body.y_range(), Stroke::new(1.0, look::LINE.gamma_multiply(0.55)));
            let fine = step / 4;
            if fine > 0 && fine as f32 * self.zoom > 7.0 {
                for i in 1..4 {
                    painter.vline(place.x((beat + i * fine) as f64), place.body.y_range(), Stroke::new(1.0, look::LINE.gamma_multiply(0.2)));
                }
            }
        }
    }

    /// Beats between labelled lines.
    fn lines(&self) -> usize {
        (0..).map(|n| 4usize << n).find(|s| *s as f32 * self.zoom >= 72.0).unwrap_or(4)
    }

    fn ruler(&mut self, ui: &mut egui::Ui, ruler: Rect, place: &Place) {
        let response = ui.interact(ruler, ui.scope_id().with("ruler"), Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, "Playhead"));
        if self.tool == Tool::Mark {
            self.draw_marks_with(ui, &response, |_| Some(None), place);
        } else if (response.dragged() || response.clicked() || response.is_pointer_button_down_on())
            && let Some(p) = response.interact_pointer_pos()
        {
            self.move_playhead(self.snap(place.beat(p.x)));
        }
        let painter = ui.painter_at(ruler.with_max_y(place.body.bottom()));
        painter.rect_filled(ruler, 0.0, look::PANEL);
        painter.hline(ruler.x_range(), ruler.bottom() - 0.5, Stroke::new(1.0, look::LINE));
        let step = self.lines();
        let from = (place.beat(ruler.left()) as usize / step) * step;
        for beat in (from..).step_by(step).take_while(|b| place.x(*b as f64) < ruler.right()) {
            let x = place.x(beat as f64);
            painter.vline(x, ruler.bottom() - 9.0..=ruler.bottom(), Stroke::new(1.0, look::DIM.gamma_multiply(0.6)));
            painter.text(pos2(x + 4.0, ruler.top() + 5.0), Align2::LEFT_TOP, clock(self.seconds(beat as f64)), FontId::proportional(11.0), look::DIM);
        }
        for m in self.project.edit.marks.iter().filter(|m| m.track.is_none()) {
            let band = Rect::from_x_y_ranges(place.x(m.from as f64)..=place.x(m.to as f64), ruler.bottom() - 6.0..=ruler.bottom());
            painter.rect_filled(band, 0.0, look::MARKED);
        }
        let x = place.x(self.playhead);
        painter.vline(x, ruler.top() + 10.0..=place.body.bottom(), Stroke::new(1.5, look::PLAYHEAD));
        let top = ruler.top() + 6.0;
        let handle = vec![pos2(x - 6.0, top), pos2(x + 6.0, top), pos2(x + 6.0, top + 8.0), pos2(x, top + 15.0), pos2(x - 6.0, top + 8.0)];
        painter.add(egui::Shape::convex_polygon(handle, look::PLAYHEAD, Stroke::NONE));
    }

    /// The empty part of the tracks: click to move the playhead there, drag to
    /// select everything in a box.
    fn back(&mut self, ui: &mut egui::Ui, place: &Place) {
        let id = ui.scope_id().with("tracks");
        let response = ui.interact(place.body, id, Sense::click_and_drag());
        if response.clicked()
            && let Some(p) = response.interact_pointer_pos()
        {
            self.selected.clear();
            self.move_playhead(self.snap(place.beat(p.x)));
        }
        if response.dragged_by(PointerButton::Primary)
            && let (Some(from), Some(to)) = (ui.input(|i| i.pointer.press_origin()), response.interact_pointer_pos())
        {
            let area = Rect::from_two_pos(from, to);
            let inside = |c: &&Clip| place.clip(c.at as f64, self.end_of(c) as f64, c.track as f32).intersects(area);
            self.selected = self.project.edit.clips.iter().filter(inside).map(|c| c.id).collect();
            let painter = ui.painter_at(place.body).with_layer_id(egui::LayerId::new(egui::Order::Foreground, id));
            painter.rect(area, 2.0, look::ACCENT.gamma_multiply(0.15), Stroke::new(1.0, look::ACCENT), StrokeKind::Inside);
        }
        if self.project.edit.clips.is_empty() && !egui::DragAndDrop::has_payload_of_type::<Source>(ui.ctx()) {
            let painter = ui.painter_at(place.body);
            let (title, about) = if self.project.edit.media.is_empty() {
                ("Import some songs to begin", "Use the Import button above, or drop music files anywhere on this window")
            } else {
                ("Drag a song down here", "Put clips on different tracks to play them on top of each other")
            };
            painter.text(place.body.center() - vec2(0.0, 12.0), Align2::CENTER_CENTER, title, look::bold(17.0), look::TEXT);
            painter.text(place.body.center() + vec2(0.0, 14.0), Align2::CENTER_CENTER, about, FontId::proportional(13.0), look::DIM);
        }
    }

    fn clips(&mut self, ui: &mut egui::Ui, place: &Place) {
        let mut ui = ui.new_child(UiBuilder::new().id_salt("clips").max_rect(place.body));
        ui.set_clip_rect(place.body.intersect(ui.clip_rect()));
        // Selected ones last, so they're on top while being dragged.
        let mut order: Vec<Clip> = self.project.edit.clips.clone();
        order.sort_by_key(|c| self.selected.contains(&c.id));
        for clip in &order {
            let end = self.end_of(clip);
            let rect = place.clip(clip.at as f64, end as f64, clip.track as f32);
            let dragging = self.drag.as_ref().is_some_and(|d| d.clip == clip.id);
            if !rect.intersects(place.body) && !dragging {
                continue;
            }
            let name = self.media(clip.media).map_or("?", |m| m.name.as_str()).to_string();
            let response = ui.interact(rect, ui.scope_id().with(clip.id), Sense::click_and_drag());
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, self.selected.contains(&clip.id), &name));
            let razor = (self.tool == Tool::Razor).then(|| response.hover_pos()).flatten();
            self.draw_clip(&ui, rect, clip, &name, response.hovered() || dragging, place);
            if let Some(p) = razor {
                let x = place.x(self.razor_at(clip, place.beat(p.x)));
                let line = ui.painter_at(rect.expand(1.0));
                line.vline(x, rect.y_range(), Stroke::new(2.0, Color32::WHITE));
            }
            self.touch_clip(&ui, clip, rect, response, place);
        }
    }

    fn markers(&mut self, ui: &mut egui::Ui, lane: Rect, place: &Place) {
        ui.painter().rect_filled(lane, 0.0, look::PANEL);
        let mut all = std::mem::take(&mut self.project.edit.markers);
        let mut naming = self.naming;
        let on = markers::Lane {
            area: lane,
            below: place.body,
            x_of: &|at| place.x(at),
            per_point: 1.0 / f64::from(place.zoom),
            time: &|at| clock(self.seconds(at)),
        };
        let go = markers::show(ui, &on, &mut all, &mut naming);
        (self.project.edit.markers, self.naming) = (all, naming);
        if let Some(at) = go {
            self.show_place(at);
        }
    }

    /// What's marked to be cut out, over the clips.
    fn marks(&mut self, ui: &mut egui::Ui, ruler: Rect, place: &Place) {
        if self.tool == Tool::Mark {
            let response = ui.interact(place.body, ui.scope_id().with("marks"), Sense::click_and_drag());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Mark parts to cut out"));
            let count = self.project.edit.tracks.len();
            self.draw_marks_with(ui, &response, |p| Some(place.track(p.y) as usize).filter(|t| *t < count).map(Some), place);
        }
        let painter = ui.painter_at(place.body);
        let show = |from: f64, to: f64, track: Option<usize>| {
            let rows = match track {
                Some(t) => place.y(t as f32)..=place.y(t as f32 + 1.0) - 1.0,
                None => ruler.bottom()..=place.y(self.project.edit.tracks.len() as f32),
            };
            let area = Rect::from_x_y_ranges(place.x(from)..=place.x(to), rows);
            painter.rect(area, 0.0, look::MARKED.gamma_multiply(0.38), Stroke::new(1.5, look::MARKED), StrokeKind::Inside);
        };
        for m in &self.project.edit.marks {
            show(m.from as f64, m.to as f64, m.track);
        }
        if let Some(from) = self.mark_from {
            show(from.min(self.playhead), from.max(self.playhead), None);
        }
    }

    /// Marks by dragging, moves a mark's end if that's what was grabbed, and
    /// removes a mark that's clicked. `track_at` is the track to mark on, if
    /// there's one there, or all of them.
    fn draw_marks_with(&mut self, ui: &egui::Ui, response: &Response, track_at: impl Fn(Pos2) -> Option<Option<usize>>, place: &Place) {
        // The ones for a single track are on top of the ones for all.
        let find = |marks: &[Mark], p: Pos2, reach: f32| {
            let here = |m: &Mark| place.x(m.from as f64) - reach <= p.x && p.x <= place.x(m.to as f64) + reach;
            let track = track_at(p)?;
            let mut found = [track, None].into_iter().filter_map(|t| marks.iter().position(|m| m.track == t && here(m)));
            found.next()
        };
        // An end within reach: the mark, and its other end.
        let end_at = |marks: &[Mark], p: Pos2| {
            let i = find(marks, p, EDGE / 2.0)?;
            let (left, right) = (place.x(marks[i].from as f64), place.x(marks[i].to as f64));
            let near = |x: f32| (p.x - x).abs() <= (EDGE / 2.0 + 1.0).min((right - left) / 3.0);
            if near(left) {
                Some((i, marks[i].to))
            } else {
                near(right).then_some((i, marks[i].from))
            }
        };
        if response.clicked()
            && let Some(i) = response.interact_pointer_pos().and_then(|p| find(&self.project.edit.marks, p, 0.0))
        {
            self.project.edit.marks.remove(i);
        }
        if response.drag_started_by(PointerButton::Primary)
            && let Some(p) = ui.input(|i| i.pointer.press_origin())
        {
            let before = self.project.edit.marks.clone();
            let mut others = before.clone();
            self.marking = if let Some((i, other)) = end_at(&before, p) {
                let track = others.remove(i).track;
                Some(Marking { anchor: other as f64, track, others, before })
            } else {
                track_at(p).map(|track| Marking { anchor: self.pull(place.beat(p.x), None, &[]), track, others, before })
            };
        }
        if response.dragged_by(PointerButton::Primary)
            && self.marking.is_some()
            && let Some(p) = ui.input(|i| i.pointer.latest_pos())
        {
            self.scroll_along(ui, p, place);
            let at = self.pull(place.beat(p.x), None, &[]);
            if let Some(m) = &self.marking {
                let mut marks = m.others.clone();
                edit::mark(&mut marks, self.mark_between(m.anchor, at, m.track));
                self.project.edit.marks = marks;
            }
            if ui.input(|i| i.key_pressed(egui::Key::Escape))
                && let Some(m) = self.marking.take()
            {
                self.project.edit.marks = m.before;
            }
        }
        if response.drag_stopped() {
            self.marking = None;
        }
        if let Some(p) = response.hover_pos() {
            let end = end_at(&self.project.edit.marks, p).is_some();
            ui.ctx().set_cursor_icon(if end { CursorIcon::ResizeHorizontal } else { CursorIcon::Crosshair });
        }
    }

    /// Scrolls when something's dragged past the edge.
    fn scroll_along(&mut self, ui: &egui::Ui, p: Pos2, place: &Place) {
        let past = (p.x - place.body.right() + 24.0).max(0.0) - (place.body.left() + 24.0 - p.x).max(0.0);
        if past != 0.0 {
            self.scroll.x = (self.scroll.x + past.clamp(-24.0, 24.0) * 0.5).max(0.0);
            ui.ctx().request_repaint();
        }
    }

    fn razor_at(&self, clip: &Clip, beat: f64) -> f64 {
        let step = self.step(clip.media).mix as f64;
        let into = ((self.snap(beat) - clip.at as f64) / step).round() * step;
        clip.at as f64 + into
    }

    fn touch_clip(&mut self, ui: &egui::Ui, clip: &Clip, rect: Rect, response: Response, place: &Place) {
        let edge = EDGE.min(rect.width() / 4.0);
        let grab_at = |x: f32| {
            if x < rect.left() + edge {
                Grab::Start
            } else if x > rect.right() - edge {
                Grab::End
            } else {
                Grab::Whole
            }
        };
        let more = ui.input(|i| i.modifiers.command || i.modifiers.shift);
        if self.tool == Tool::Razor {
            if response.clicked()
                && let Some(p) = response.interact_pointer_pos()
            {
                self.split(clip.id, self.razor_at(clip, place.beat(p.x)));
            }
            response.on_hover_cursor(CursorIcon::Crosshair);
            return;
        }
        if response.clicked() {
            if !more {
                self.selected = vec![clip.id];
            } else if self.selected.contains(&clip.id) {
                self.selected.retain(|id| *id != clip.id);
            } else {
                self.selected.push(clip.id);
            }
        }
        if response.double_clicked() {
            // Show where it came from.
            self.source = Some(Source { media: clip.media, stems: clip.stems });
        }
        if response.secondary_clicked() && !self.selected.contains(&clip.id) {
            self.selected = vec![clip.id];
        }
        if response.drag_started_by(PointerButton::Primary)
            && let Some(p) = ui.input(|i| i.pointer.press_origin())
        {
            if !self.selected.contains(&clip.id) {
                self.selected = vec![clip.id];
            }
            self.drag = Some(Drag {
                grab: grab_at(p.x),
                clip: clip.id,
                origin: (place.beat(p.x), place.track(p.y)),
                before: self.project.edit.clone(),
                next_id: self.project.next_id,
            });
        }
        if self.drag.as_ref().is_some_and(|d| d.clip == clip.id) {
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                if let Some(drag) = self.drag.take() {
                    self.project.edit = drag.before;
                }
            } else if response.dragged_by(PointerButton::Primary)
                && let Some(p) = ui.input(|i| i.pointer.latest_pos())
            {
                self.scroll_along(ui, p, place);
                self.drag_to(place.beat(p.x), place.track(p.y), ui.input(|i| i.modifiers.alt));
            }
            if !response.dragged() {
                self.drag = None;
            }
        }
        if let Some(p) = response.hover_pos() {
            let icon = if grab_at(p.x) == Grab::Whole { CursorIcon::Default } else { CursorIcon::ResizeHorizontal };
            ui.ctx().set_cursor_icon(if response.dragged() && icon == CursorIcon::Default { CursorIcon::Grabbing } else { icon });
        }
        response.context_menu(|ui| {
            panels::commands(self, ui, &[Command::Split, Command::Duplicate, Command::Cut, Command::Copy, Command::Delete, Command::CloseGap]);
        });
    }

    /// Follows a drag, starting each time from how things were before it, so
    /// what was covered on the way comes back.
    fn drag_to(&mut self, beat: f64, track: f64, copy: bool) {
        let Some(Drag { grab, clip, origin, before, next_id }) = &self.drag else { return };
        let (grab, id, origin, next_id) = (*grab, *clip, *origin, *next_id);
        self.project.edit = before.clone();
        let Some(clip) = self.clip(id).cloned() else { return };
        // Not next_id: that would reuse numbers copies are given below.
        let mut fresh = next_id;
        let step = self.step(clip.media);
        let (len, by) = (clip.len(step), beat - origin.0);
        match grab {
            Grab::Whole => {
                let moving: Vec<Clip> = self.project.edit.clips.iter().filter(|c| self.selected.contains(&c.id)).cloned().collect();
                let first = moving.iter().map(|c| c.at).min().unwrap_or(0) as i64;
                let at = self.pull(clip.at as f64 + by, Some(len as f64), &self.selected);
                let along = (at.round() as i64 - clip.at as i64).max(-first);
                let (top, bottom) = (moving.iter().map(|c| c.track).min().unwrap_or(0) as i64, moving.iter().map(|c| c.track).max().unwrap_or(0) as i64);
                // As far as one new track, below the last.
                let down = (track.floor() as i64 - origin.1.floor() as i64).clamp(-top, self.project.edit.tracks.len() as i64 - bottom);
                self.add_tracks((bottom + down) as usize + 1);
                if copy {
                    // The originals stay, under numbers of their own.
                    for c in &moving {
                        self.project.edit.clips.push(Clip { id: fresh, ..c.clone() });
                        fresh += 1;
                    }
                }
                for c in self.project.edit.clips.iter_mut().filter(|c| self.selected.contains(&c.id)) {
                    c.at = (c.at as i64 + along) as usize;
                    c.track = (c.track as i64 + down) as usize;
                }
                self.project.next_id = fresh;
                self.cover();
            }
            Grab::Start | Grab::End => {
                // Trimming stops at the next clip along.
                let others = || self.project.edit.clips.iter().filter(|c| c.id != id && c.track == clip.track);
                let steps = |beats: f64| (beats / step.mix as f64).round() as i64;
                let all = (len / step.mix) as i64;
                let mut new = clip.clone();
                if grab == Grab::Start {
                    let wall = others().map(|c| self.end_of(c)).filter(|e| *e <= clip.at).max().unwrap_or(0);
                    let back = ((clip.at - wall) / step.mix).min(clip.first / step.song) as i64;
                    let by = steps(self.pull(clip.at as f64 + by, None, &[id]) - clip.at as f64).clamp(-back, all - 1);
                    new.at = (clip.at as i64 + by * step.mix as i64) as usize;
                    new.first = (clip.first as i64 + by * step.song as i64) as usize;
                    new.beats = (all - by) as usize * step.song;
                } else {
                    let end = clip.at + len;
                    let wall = others().map(|c| c.at).filter(|at| *at >= end).min().unwrap_or(usize::MAX);
                    let left = self.loaded(clip.media).map_or(0, |l| (l.song.beats.beats.len() - 1).saturating_sub(clip.first + clip.beats)) / step.song;
                    let on = ((wall - end) / step.mix).min(left) as i64;
                    let by = steps(self.pull(end as f64 + by, None, &[id]) - end as f64).clamp(1 - all, on);
                    new.beats = (all + by) as usize * step.song;
                }
                if let Some(c) = self.project.edit.clips.iter_mut().find(|c| c.id == id) {
                    *c = new;
                }
            }
        }
    }

    /// Where something dragged to this beat lands: on an edge nearby or the
    /// playhead, or else on the grid. With a length, its end is pulled too.
    fn pull(&self, beat: f64, len: Option<f64>, moving: &[u64]) -> f64 {
        let near = f64::from(PULL / self.zoom);
        let still = self.project.edit.clips.iter().filter(|c| !moving.contains(&c.id));
        let edges = still.flat_map(|c| [c.at as f64, self.end_of(c) as f64]).chain([self.playhead.round()]).chain(self.project.edit.markers.iter().map(|m| m.at.round()));
        let spots = edges.flat_map(|e| [Some(e), len.map(|len| e - len)]).flatten().filter(|e| *e >= 0.0);
        let best = spots.min_by(|a, b| (a - beat).abs().total_cmp(&(b - beat).abs())).filter(|e| (e - beat).abs() < near);
        let grid = self.snap(beat);
        best.filter(|e| (e - beat).abs() <= (grid - beat).abs() || self.snap_bars && near < 2.0).unwrap_or(grid)
    }

    /// A song or its pieces being dragged in.
    fn dropping(&mut self, ui: &mut egui::Ui, place: &Place) {
        let Some(source) = egui::DragAndDrop::payload::<Source>(ui.ctx()).map(|s| *s) else { return };
        let Some(p) = ui.input(|i| i.pointer.latest_pos()).filter(|p| place.body.contains(*p)) else { return };
        let len = self.clips_of(source).1;
        if len == 0 {
            return;
        }
        let at = self.pull(place.beat(p.x), None, &[]);
        let track = (place.track(p.y) as usize).min(self.project.edit.tracks.len());
        let ghost = place.clip(at, at + len as f64, track as f32);
        let tint = self.tint(source.media);
        let painter = ui.painter_at(place.body);
        painter.rect(ghost, 5.0, tint.middle.gamma_multiply(0.6), Stroke::new(2.0, tint.bright), StrokeKind::Inside);
        if ui.input(|i| i.pointer.any_released()) {
            egui::DragAndDrop::clear_payload(ui.ctx());
            self.place(source, at as usize, track);
        }
    }

    fn draw_clip(&self, ui: &egui::Ui, rect: Rect, clip: &Clip, name: &str, lit: bool, place: &Place) {
        let tint = self.tint(clip.media);
        let selected = self.selected.contains(&clip.id);
        let edit = &self.project.edit;
        let solo = edit.tracks.iter().any(|t| t.solo);
        let heard = edit.tracks.get(clip.track).is_none_or(|t| if solo { t.solo } else { !t.mute });
        let shade = |c: Color32| if heard { c } else { c.lerp_to_gamma(Color32::from_gray(40), 0.75) };
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 5.0, shade(tint.dark));
        let header = rect.with_max_y(rect.top() + HEADER);
        painter.rect_filled(header, CornerRadius { nw: 5, ne: 5, sw: 0, se: 0 }, shade(tint.middle));
        if lit {
            painter.rect_filled(rect, 5.0, Color32::from_white_alpha(12));
        }
        let seen = rect.intersect(place.body);
        let wave = Rect::from_min_max(pos2(rect.left(), header.bottom()), rect.max).shrink2(vec2(0.0, 3.0));
        if let Some(l) = self.loaded(clip.media) {
            draw_wave(&painter, l, clip, wave, seen, shade(tint.bright));
        }
        // The song's own markers go wherever its clips do.
        if let (Some(l), Some(media)) = (self.loaded(clip.media), self.media(clip.media)) {
            for m in &media.markers {
                let into = (l.beat_at(m.at) - clip.first as f64) / clip.beats as f64;
                if (0.0..1.0).contains(&into) {
                    let x = rect.left() + rect.width() * into as f32;
                    painter.vline(x, wave.y_range(), Stroke::new(1.5, look::MARKER));
                    painter.text(pos2(x + 3.0, wave.bottom() - 1.0), Align2::LEFT_BOTTOM, &m.name, look::bold(10.0), look::MARKER);
                }
            }
        }
        let beats = |b: f32| b * self.zoom;
        // Fades are drawn as the line the sound follows.
        let line = Stroke::new(1.5, Color32::from_white_alpha(170));
        if clip.fade_in > 0.0 {
            painter.line_segment([wave.left_bottom(), pos2(rect.left() + beats(clip.fade_in), wave.top())], line);
        }
        if clip.fade_out > 0.0 {
            painter.line_segment([pos2(rect.right() - beats(clip.fade_out), wave.top()), wave.right_bottom()], line);
        }
        let title = match panels::describe(clip.stems) {
            Some(pieces) => format!("{pieces} · {name}"),
            None => name.to_string(),
        };
        // Kept in sight when the start of the clip is scrolled away.
        let at = pos2(seen.left().max(rect.left()) + 6.0, header.center().y);
        ui.painter_at(header.shrink2(vec2(4.0, 0.0))).text(at, Align2::LEFT_CENTER, title, look::bold(11.5), Color32::from_white_alpha(if heard { 255 } else { 120 }));
        let edge = if selected { Stroke::new(2.0, Color32::WHITE) } else { Stroke::new(1.0, shade(tint.bright).gamma_multiply(0.55)) };
        painter.rect_stroke(rect, 5.0, edge, StrokeKind::Inside);
    }

    /// The tracks' names, and mute, solo and volume.
    fn heads(&mut self, ui: &mut egui::Ui, area: Rect, place: &Place) {
        let mut ui = ui.new_child(UiBuilder::new().id_salt("heads").max_rect(area));
        ui.set_clip_rect(area.intersect(ui.clip_rect()));
        ui.painter().rect_filled(area, 0.0, look::PANEL);
        let mut remove = None;
        let count = self.project.edit.tracks.len();
        for (i, track) in self.project.edit.tracks.iter_mut().enumerate() {
            let row = Rect::from_x_y_ranges(area.x_range(), place.y(i as f32)..=place.y(i as f32 + 1.0) - 1.0);
            if !row.intersects(area) {
                continue;
            }
            ui.painter().rect_filled(row, 0.0, look::CARD);
            let mut ui = ui.new_child(UiBuilder::new().id_salt(("track", i)).max_rect(row.shrink2(vec2(8.0, 6.0))));
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            ui.horizontal(|ui| {
                let name = egui::TextEdit::singleline(&mut track.name).id_salt(("name", i)).font(look::bold(13.0)).frame(egui::Frame::NONE).desired_width(area.width() - 48.0);
                ui.add(name).on_hover_text("Click to rename");
                let more = look::icon_button(ui, look::icon::MORE, "Track options");
                egui::Popup::menu(&more).show(|ui| {
                    if ui.add_enabled(count > 1, egui::Button::new("Remove this track and its clips")).clicked() {
                        remove = Some(i);
                    }
                });
            });
            ui.horizontal(|ui| {
                look::letter(ui, "M", "Mute", &mut track.mute, look::PLAYHEAD);
                look::letter(ui, "S", "Solo: only hear tracks with this on", &mut track.solo, Color32::from_rgb(240, 205, 70));
                ui.add_space(4.0);
                ui.spacing_mut().slider_width = 74.0;
                let volume = ui.add(egui::Slider::new(&mut track.volume, -30.0..=12.0).show_value(false));
                volume.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, "Track volume"));
                if volume.double_clicked() {
                    track.volume = 0.0;
                }
                volume.on_hover_text(format!("Volume {:+.1} dB. Double-click to reset", track.volume));
            });
        }
        let add = Rect::from_min_size(pos2(area.left() + 8.0, place.y(count as f32) + 8.0), vec2(area.width() - 16.0, 28.0));
        let mut below = ui.new_child(UiBuilder::new().id_salt("add track").max_rect(add));
        if look::small(&mut below, look::icon::ADD, "Add track", true).clicked() {
            self.add_tracks(count + 1);
        }
        if let Some(i) = remove {
            self.remove_track(i);
        }
        ui.painter().vline(area.right() - 0.5, area.y_range(), Stroke::new(1.0, look::LINE));
    }

    fn scroll_bar(&mut self, ui: &mut egui::Ui, area: Rect) {
        ui.painter().rect_filled(area, 0.0, look::PANEL);
        let all = self.extent() * self.zoom;
        if all <= area.width() {
            return;
        }
        let scale = area.width() / all;
        let width = (area.width() * scale).max(30.0);
        let room = (area.width() - width) / (all - area.width());
        let handle = Rect::from_min_size(area.min + vec2(self.scroll.x * room, 2.0), vec2(width, area.height() - 4.0));
        let response = ui.interact(handle, ui.scope_id().with("scroll"), Sense::drag());
        if response.dragged() {
            self.scroll.x += response.drag_delta().x / room;
        }
        let color = if response.hovered() || response.dragged() { look::DIM } else { look::RAISED };
        ui.painter().rect_filled(handle, 4.0, color);
    }
}

fn draw_wave(painter: &egui::Painter, l: &Loaded, clip: &Clip, area: Rect, seen: Rect, color: Color32) {
    let beats = &l.song.beats.beats;
    let last = beats.len() - 1;
    let time = |b: usize| (beats[b.min(last)] / l.seconds()) as f32;
    let (a, b) = (time(clip.first), time(clip.first + clip.beats));
    let at = |x: f32| a + (b - a) * ((x - area.left()) / area.width()).clamp(0.0, 1.0);
    let half = area.height() / 2.0;
    let mut x = seen.left();
    while x < seen.right() {
        let [lo, hi] = l.shape(clip.stems, at(x), at(x + 1.0));
        painter.vline(x, area.center().y - hi * half..=area.center().y - lo * half + 0.5, Stroke::new(1.0, color));
        x += 1.0;
    }
}

/// Shows what's being carried beside the pointer.
pub fn carried(ctx: &egui::Context, at: Pos2, name: &str, tint: look::Tint) {
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("carried")));
    let text = painter.layout_no_wrap(name.into(), look::bold(12.5), Color32::WHITE);
    let chip = Rect::from_min_size(at + vec2(14.0, 10.0), text.size() + vec2(20.0, 10.0));
    painter.rect_filled(chip, 6.0, tint.middle);
    painter.galley(chip.min + vec2(10.0, 5.0), text, look::TEXT);
}
