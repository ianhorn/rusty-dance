//! Everything around the timeline: the menus, the songs, the source, the
//! selected clip's settings, and the play bar.

use eframe::egui::{self, Align, Color32, Layout, Margin, RichText, Sense, Stroke, UiBuilder, vec2};
use rusty_mixer::{make::clock, plan::Part};

use crate::{
    desk::{Auto, Command, Desk, Source, State, Tool, describe_speed},
    edit::{MUSIC, Media, Stems},
    look::{self, icon},
    markers,
    player::What,
    timeline, wave,
};

pub fn stem_name(part: Part) -> &'static str {
    match part {
        Part::Drums => "Drums",
        Part::Bass => "Bass",
        Part::Other => "Other",
        Part::Vocals => "Vocals",
    }
}

fn stem_hint(part: Part) -> &'static str {
    match part {
        Part::Drums => "The drums",
        Part::Bass => "The bass",
        Part::Other => "Guitars, keys and everything else but the voice",
        Part::Vocals => "The voice",
    }
}

/// What everything but the voice is called.
const NO_VOCALS: &str = "No vocals";

/// The pieces that play.
pub fn describe(stems: Stems) -> String {
    if stems == MUSIC {
        return NO_VOCALS.into();
    }
    if stems == [true; 4] {
        return "With vocals".into();
    }
    let names: Vec<&str> = Part::ALL.into_iter().zip(stems).filter(|(_, on)| *on).map(|(p, _)| stem_name(p)).collect();
    if names.is_empty() { "Silent".into() } else { names.join(" + ") }
}

/// Menu items for these commands, with their keys.
pub fn commands(desk: &mut Desk, ui: &mut egui::Ui, list: &[Command]) {
    for command in list {
        let (label, key) = match command {
            Command::Undo => ("Undo", "Ctrl+Z"),
            Command::Redo => ("Redo", "Ctrl+Y"),
            Command::Cut => ("Cut", "Ctrl+X"),
            Command::Copy => ("Copy", "Ctrl+C"),
            Command::Paste => ("Paste at the playhead", "Ctrl+V"),
            Command::Duplicate => ("Duplicate", "Ctrl+D"),
            Command::Delete => ("Delete", "Del"),
            Command::CloseGap => ("Delete and close the gap", "Shift+Del"),
            Command::SelectAll => ("Select all", "Ctrl+A"),
            Command::Split => ("Split at the playhead", "S"),
            Command::DropMarker => ("Drop a marker", "M"),
            Command::NextMarker => ("Go to the next marker", "Shift+M"),
            Command::PreviousMarker => ("Go to the previous marker", "Ctrl+Shift+M"),
            Command::CutFrom => ("Start a part to cut out", "I"),
            Command::CutTo => ("End the part to cut out", "O"),
            Command::CutOut => ("Cut out what's marked", "Enter"),
            Command::CutOutSilent => ("Cut out, leaving silence", "Shift+Enter"),
            Command::ClearMarks => ("Keep what's marked after all", ""),
        };
        if ui.add_enabled(desk.can(*command), egui::Button::new(label).shortcut_text(key)).clicked() {
            desk.run(*command);
        }
    }
}

fn frame(fill: Color32, x: i8, y: i8) -> egui::Frame {
    egui::Frame::new().fill(fill).inner_margin(Margin::symmetric(x, y))
}

impl Desk {
    pub fn panels(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("menus").frame(frame(look::BACK, 10, 4)).show(ui, |ui| self.menus(ui));
        egui::Panel::bottom("status").exact_size(26.0).resizable(false).frame(frame(look::PANEL, 12, 3)).show(ui, |ui| self.status(ui));
        let height = ui.available_height();
        let upper = egui::Panel::top("upper").resizable(true).default_size(height * 0.44).min_size(210.0).max_size((height - 230.0).max(220.0));
        upper.frame(frame(look::BACK, 0, 0)).show(ui, |ui| {
            egui::Panel::left("media").resizable(true).default_size(310.0).min_size(220.0).max_size(520.0).frame(frame(look::PANEL, 10, 8)).show(ui, |ui| self.media_panel(ui));
            egui::Panel::right("clip").resizable(false).exact_size(270.0).frame(frame(look::PANEL, 12, 8)).show(ui, |ui| self.clip_panel(ui));
            egui::CentralPanel::default().frame(frame(look::PANEL, 12, 8)).show(ui, |ui| self.source_panel(ui));
        });
        egui::Panel::top("tools").exact_size(46.0).resizable(false).frame(frame(look::RIBBON, 10, 4)).show(ui, |ui| self.tools(ui));
        egui::CentralPanel::default().frame(frame(look::BACK, 0, 0)).show(ui, |ui| self.timeline(ui));
        self.auto_dialog(ui.ctx().clone());
        self.save_as_dialog(ui.ctx().clone());
    }

    fn menus(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            look::logo(ui, 15.0);
            ui.add_space(12.0);
            egui::MenuBar::new().ui(ui, |ui| {
                ui.spacing_mut().button_padding = vec2(9.0, 4.0);
                ui.menu_button("File", |ui| {
                    if ui.add(egui::Button::new("Import songs…").shortcut_text("Ctrl+I")).clicked() {
                        self.pick_songs();
                    }
                    if ui.button("Import a split song…").on_hover_text("Choose a folder of pieces saved by rusty-mixer. They aren't split again").clicked() {
                        self.pick_split_song();
                    }
                    ui.separator();
                    if ui.add(egui::Button::new("Save").shortcut_text("Ctrl+S")).clicked() {
                        self.save_now();
                    }
                    if ui.add(egui::Button::new("Save as…").shortcut_text("Ctrl+Shift+S")).on_hover_text("Makes a separate copy of the project to carry on with").clicked() {
                        self.ask_save_as();
                    }
                    if ui.button("Open the project's folder").clicked() {
                        let _ = std::process::Command::new("explorer").arg(self.dir()).spawn();
                    }
                    ui.separator();
                    self.export_items(ui);
                    ui.separator();
                    if ui.button("Close project").clicked() {
                        self.leave = true;
                    }
                });
                ui.menu_button("Edit", |ui| {
                    use Command::*;
                    commands(self, ui, &[Undo, Redo]);
                    ui.separator();
                    commands(self, ui, &[Cut, Copy, Paste, Duplicate, Delete, CloseGap]);
                    ui.separator();
                    commands(self, ui, &[Split, SelectAll]);
                    ui.separator();
                    commands(self, ui, &[DropMarker, NextMarker, PreviousMarker]);
                    ui.separator();
                    commands(self, ui, &[CutFrom, CutTo, CutOut, CutOutSilent, ClearMarks]);
                });
                ui.menu_button("Auto mix", |ui| {
                    let whole = self.whole_songs();
                    for (blend, label, hint) in [
                        (false, "Mashup…", "The drums of one song under the tune of another, then swapped"),
                        (true, "Blend…", "Two whole songs woven together"),
                    ] {
                        let button = ui.add_enabled(whole.len() >= 2 && !self.arranging, egui::Button::new(label));
                        if button.on_hover_text(hint).on_disabled_hover_text("Needs two songs in the project").clicked() {
                            let picks: Vec<u64> = whole.iter().copied().take(2).collect();
                            self.auto = Some(Auto { blend, rounds: picks.len(), picks, vocals: false });
                        }
                    }
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can = !self.project.edit.clips.is_empty() && !self.saving;
                let export = ui.add_enabled(can, egui::Button::new(RichText::new("Export").font(look::bold(13.0)).color(Color32::WHITE)).fill(look::ACCENT));
                egui::Popup::menu(&export).show(|ui| self.export_items(ui));
                ui.add_space(8.0);
                if look::icon_if(ui, icon::REDO, "Redo (Ctrl+Y)", self.can(Command::Redo)).clicked() {
                    self.run(Command::Redo);
                }
                if look::icon_if(ui, icon::UNDO, "Undo (Ctrl+Z)", self.can(Command::Undo)).clicked() {
                    self.run(Command::Undo);
                }
            });
        });
        // In the middle of the window, whatever is on either side.
        let middle = egui::Rect::from_center_size(ui.min_rect().center(), vec2(ui.min_rect().width() - 480.0, 24.0));
        let name = egui::Label::new(RichText::new(self.name()).font(look::bold(13.5))).truncate().selectable(false);
        ui.put(middle, name).on_hover_text(format!("{}\nChanges are saved as you make them", self.file.display()));
    }

    fn export_items(&mut self, ui: &mut egui::Ui) {
        let can = !self.project.edit.clips.is_empty() && !self.saving;
        if ui.add_enabled(can, egui::Button::new("Export the mix…").shortcut_text("Ctrl+E")).on_hover_text("One MP3 or WAV file").clicked() {
            self.export_mix();
        }
        if ui.add_enabled(can, egui::Button::new("Export each track…")).on_hover_text("A WAV file for each track, which line up with each other").clicked() {
            self.export_tracks();
        }
    }

    fn whole_songs(&self) -> Vec<u64> {
        self.project.edit.media.iter().map(|m| m.id).filter(|id| self.loaded(*id).is_some_and(|l| l.song.whole())).collect()
    }

    // The songs in the project

    fn media_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            look::title(ui, "Media");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if look::small(ui, icon::ADD, "Import", true).on_hover_text("Choose songs (Ctrl+I), or drop them on the window").clicked() {
                    self.pick_songs();
                }
            });
        });
        ui.add_space(2.0);
        if self.project.edit.media.is_empty() {
            let (rect, response) = ui.allocate_exact_size(ui.available_size() - vec2(0.0, 4.0), Sense::click());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Import songs"));
            let edge = if response.hovered() { look::ACCENT } else { look::LINE };
            ui.painter().rect(rect, 8.0, look::BACK, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
            let text = "Drop songs here, or click to choose them.\n\nEach one is copied into the project and split into drums, bass, other and vocals. That takes a minute or so, once. A folder of a song that's already split works too.";
            ui.scope_builder(UiBuilder::new().max_rect(rect.shrink(18.0)).layout(Layout::top_down(Align::Center)), |ui| {
                ui.add_space((rect.height() * 0.5 - 80.0).max(0.0));
                ui.add(egui::Label::new(RichText::new(text).color(look::DIM)).selectable(false));
            });
            if response.clicked() {
                self.pick_songs();
            }
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let ids: Vec<u64> = self.project.edit.media.iter().map(|m| m.id).collect();
            for id in ids {
                self.media_rows(ui, id);
                ui.add_space(5.0);
            }
        });
    }

    fn media_rows(&mut self, ui: &mut egui::Ui, id: u64) {
        let Some(name) = self.media(id).map(|m| m.name.clone()) else { return };
        let (about, bad) = match self.songs.get(&id) {
            Some(State::Ready(l)) => (format!("{:.0} BPM · {} · {}", l.song.bpm, l.song.key, clock(l.seconds())), false),
            Some(State::Preparing(_, true)) => ("Already split. Loading it…".into(), false),
            Some(State::Preparing(since, false)) => (format!("Splitting into pieces… {}s", since.elapsed().as_secs()), false),
            Some(State::Failed(why)) => (why.clone(), true),
            Some(State::Waiting) | None => ("Waiting its turn".into(), false),
        };
        let ready = self.loaded(id).is_some();
        let whole = self.loaded(id).is_some_and(|l| l.song.whole());
        let song = self.media_row(ui, id, MUSIC, &name, Some((&about, bad)), whole);
        song.context_menu(|ui| {
            if ui.add_enabled(ready, egui::Button::new("Add to the end of the mix")).clicked() {
                let end = self.end();
                self.place_free(Source { media: id, stems: MUSIC }, end);
            }
            if ui.button("Show its files").on_hover_text("The song and the pieces it was split into").clicked() {
                self.show_files(id);
            }
            ui.separator();
            if ui.button("Remove from the project").on_hover_text("Its files stay in the project's folder").clicked() {
                self.remove_media(id);
            }
        });
        if whole && !self.folded.contains(&id) {
            self.media_row(ui, id, MUSIC, NO_VOCALS, None, false);
            for (i, part) in Part::ALL.into_iter().enumerate() {
                self.media_row(ui, id, std::array::from_fn(|j| i == j), stem_name(part), None, false);
            }
        }
    }

    /// A song, or one of its pieces, to click or drag to the timeline.
    fn media_row(&mut self, ui: &mut egui::Ui, id: u64, stems: Stems, name: &str, about: Option<(&str, bool)>, folds: bool) -> egui::Response {
        let source = Source { media: id, stems };
        let ready = self.loaded(id).is_some();
        let chosen = self.source.is_some_and(|s| s.media == id && if about.is_some() { !folds || self.folded.contains(&id) } else { s.stems == stems });
        let height = if about.is_some() { 40.0 } else { 24.0 };
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), if ready { Sense::click_and_drag() } else { Sense::click() });
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ready, chosen, name));
        let tint = self.tint(id);
        let painter = ui.painter_at(rect);
        let fill = if chosen { look::ACCENT.gamma_multiply(0.35) } else if response.hovered() { look::RAISED.gamma_multiply(0.6) } else if about.is_some() { look::CARD } else { Color32::TRANSPARENT };
        painter.rect_filled(rect, 5.0, fill);
        let color = |bad| if bad { ui.visuals().error_fg_color } else { look::DIM };
        let clip = |text: &str, font: egui::FontId, color: Color32, width: f32| {
            let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
            ui.painter().layout_job(job)
        };
        if let Some((about, bad)) = about {
            painter.rect_filled(egui::Rect::from_min_size(rect.min + vec2(4.0, 7.0), vec2(3.0, height - 14.0)), 2.0, if ready { tint.bright } else { look::RAISED });
            let width = rect.width() - 44.0;
            painter.galley(rect.min + vec2(14.0, 3.0), clip(name, look::bold(13.5), look::TEXT, width), look::TEXT);
            painter.galley(rect.min + vec2(14.0, 21.0), clip(about, egui::FontId::proportional(12.0), color(bad), width), look::DIM);
            if folds {
                let folded = self.folded.contains(&id);
                let corner = egui::Rect::from_center_size(rect.right_center() - vec2(16.0, 0.0), vec2(26.0, 26.0));
                let arrow = ui.interact(corner, response.id.with("fold"), Sense::click());
                arrow.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Show or hide its pieces"));
                let glyph = if folded { icon::RIGHT } else { icon::DOWN };
                painter.text(corner.center(), egui::Align2::CENTER_CENTER, glyph, look::icons(11.0), if arrow.hovered() { look::TEXT } else { look::DIM });
                if arrow.clicked() {
                    if folded {
                        self.folded.retain(|f| *f != id);
                    } else {
                        self.folded.push(id);
                    }
                }
            }
        } else {
            painter.circle_filled(rect.left_center() + vec2(24.0, 0.0), 3.5, tint.bright);
            painter.text(rect.left_center() + vec2(36.0, 0.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), look::TEXT);
        }
        if response.clicked() || response.drag_started() {
            self.source = Some(source);
        }
        if response.double_clicked() {
            self.listen(source, self.media(id).and_then(|m| m.mark).map_or(0.0, |(from, _)| from));
        }
        self.carry(ui, &response, source, name);
        match about {
            Some((about, true)) => response.on_hover_text(about),
            _ if ready => response.on_hover_text("Drag it to the timeline. Double-click to listen"),
            _ => response,
        }
    }

    /// Lets something be dragged to the timeline.
    fn carry(&self, ui: &egui::Ui, response: &egui::Response, source: Source, name: &str) {
        if !response.sense.senses_drag() {
            return;
        }
        response.dnd_set_drag_payload(source);
        if response.dragged()
            && let Some(at) = ui.input(|i| i.pointer.latest_pos())
        {
            timeline::carried(ui.ctx(), at, name, self.tint(source.media));
        }
    }

    // The song being looked at

    fn source_panel(&mut self, ui: &mut egui::Ui) {
        let Some((source, loaded)) = self.source.and_then(|s| Some((s, self.loaded(s.media)?.clone()))) else {
            look::title(ui, "Source");
            ui.centered_and_justified(|ui| {
                ui.add(egui::Label::new(RichText::new("Click a song to see it here, listen to it, and mark the stretch you want").color(look::DIM)).selectable(false));
            });
            return;
        };
        let Some(media) = self.media(source.media).cloned() else { return };
        let tint = self.tint(source.media);
        self.look_at(source.media);
        if ui.input(|i| i.pointer.any_pressed()) && ui.rect_contains_pointer(ui.max_rect()) {
            self.on_top = true;
        }
        ui.horizontal(|ui| {
            look::title(ui, "Source");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ending = self.top.cut_from.is_some();
                let hint = if ending { "End the part to leave out here (O)" } else { "Start a part to leave out here (I). Or pick the cut marker (X) and drag" };
                if look::icon_button(ui, icon::MARK, hint).clicked() {
                    self.run(if ending { Command::CutTo } else { Command::CutFrom });
                }
                if look::icon_button(ui, icon::FLAG, "Drop a marker in this song (M)").clicked() {
                    self.run(Command::DropMarker);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&media.name).color(look::DIM)).truncate());
                });
            });
        });
        ui.horizontal(|ui| {
            let mut stems = source.stems;
            for (part, on) in Part::ALL.into_iter().zip(&mut stems) {
                if loaded.song.has(part.stem()) {
                    look::pill(ui, stem_name(part), on, tint.bright).on_hover_text(stem_hint(part));
                }
            }
            if stems != source.stems {
                self.source = Some(Source { stems, ..source });
                // Carry on with the new choice if it's being listened to.
                if let Some((What::Media(_), t)) = self.player.position() {
                    self.listen(Source { stems, ..source }, t);
                }
            }
        });
        let playing = self.player.position().and_then(|(w, t)| (w == What::Media(source.media)).then_some(t));
        let mut media = self.media(source.media).cloned().unwrap_or(media);
        // Markers and what's cut have a strip of their own, when there are any.
        let strip = if media.markers.is_empty() && media.cuts.is_empty() { 0.0 } else { markers::LANE };
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        let (lane, _) = ui.allocate_exact_size(vec2(ui.available_width().max(100.0), strip), egui::Sense::hover());
        let height = (ui.available_height() - 44.0 - gap).max(50.0);
        let cutting = self.top.drag.or(self.top.cut_from.map(|from| (from.min(self.top.at), from.max(self.top.at))));
        let cuts: Vec<(f64, f64)> = media.cuts.iter().copied().chain(cutting).collect();
        let here = playing.or((self.top.at > 0.0).then_some(self.top.at));
        let shape = |a: f32, b: f32| loaded.shape(source.stems, a, b);
        let picked = wave::show(ui, &shape, loaded.seconds(), media.mark, &cuts, here, height, tint.bright);
        ui.spacing_mut().item_spacing.y = gap;
        self.song_marks(ui, lane, height, &mut media, loaded.seconds());
        let set_mark = |desk: &mut Desk, mark| {
            if let Some(m) = desk.project.edit.media.iter_mut().find(|m| m.id == source.media) {
                m.mark = mark;
            }
        };
        if let Some((a, b)) = picked.dragged.filter(|(a, b)| b - a > 0.05) {
            if self.tool == Tool::Mark {
                self.top.drag = Some((a, b));
            } else {
                set_mark(self, Some((a, b)));
            }
        }
        if picked.done
            && let Some((a, b)) = self.top.drag.take()
            && let Some(m) = self.song_mut(source.media)
        {
            m.cut(a, b);
        }
        if let Some(t) = picked.clicked {
            self.listen(source, t);
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let fetching = self.fetching.is_some_and(|(s, ..)| s == source);
            let (glyph, label) = if playing.is_some() || fetching { (icon::STOP, "Stop") } else { (icon::PLAY, "Listen") };
            if look::small(ui, glyph, label, true).clicked() {
                if playing.is_some() || fetching {
                    self.fetching = None;
                    self.player.stop();
                } else {
                    self.listen(source, media.mark.map_or(0.0, |(from, _)| from));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if look::small(ui, icon::ADD, "Add at playhead", true).on_hover_text("On the first track with room for it").clicked() {
                    let at = self.snap(self.playhead);
                    self.place_free(source, at);
                }
                let handle = look::small_drag(ui, icon::GRIP, "Drag to timeline");
                self.carry(ui, &handle, source, &media.name);
                // In whatever room is left between the buttons.
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if let Some((a, b)) = media.mark {
                        ui.add(egui::Label::new(format!("{} – {}", clock(a), clock(b))).truncate());
                        if look::icon_button(ui, icon::CLOSE, "Use the whole song").clicked() {
                            set_mark(self, None);
                        }
                    } else {
                        ui.add(egui::Label::new(RichText::new("Whole song. Drag across it to mark a stretch").color(look::DIM)).truncate());
                    }
                });
            });
        });
    }

    /// A song's own markers, and handles for the parts of it to leave out.
    fn song_marks(&mut self, ui: &mut egui::Ui, lane: egui::Rect, height: f32, media: &mut Media, seconds: f64) {
        if lane.height() == 0.0 {
            return;
        }
        let x_of = |t: f64| lane.left() + (t / seconds) as f32 * lane.width();
        let mut remove = None;
        for (i, (a, b)) in media.cuts.iter().enumerate() {
            let band = egui::Rect::from_x_y_ranges(x_of(*a)..=x_of(*b).max(x_of(*a) + 6.0), lane.top() + 1.0..=lane.bottom());
            let response = ui.interact(band, ui.scope_id().with(("cut", i)), egui::Sense::click());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Part to leave out"));
            ui.painter().rect_filled(band, 2.0, look::MARKED.gamma_multiply(if response.hovered() { 1.0 } else { 0.7 }));
            if response.on_hover_text(format!("{} – {} is left out when you add this song. Click to keep it after all", clock(*a), clock(*b))).clicked() {
                remove = Some(i);
            }
        }
        let on = markers::Lane {
            area: lane,
            below: egui::Rect::from_min_size(lane.left_bottom(), vec2(lane.width(), height)),
            x_of: &x_of,
            per_point: seconds / f64::from(lane.width()),
            time: &|at| clock(at),
        };
        let go = markers::show(ui, &on, &mut media.markers, &mut self.naming);
        media.markers.iter_mut().for_each(|m| m.at = m.at.min(seconds));
        if let Some(i) = remove {
            media.cuts.remove(i);
        }
        let (cuts, places) = (media.cuts.clone(), media.markers.clone());
        if let Some(m) = self.song_mut(media.id) {
            (m.cuts, m.markers) = (cuts, places);
        }
        if let Some(at) = go {
            self.go_to_top(at);
        }
    }

    // The selected clips, or the project if there aren't any

    fn clip_panel(&mut self, ui: &mut egui::Ui) {
        let first = self.project.edit.clips.iter().find(|c| self.selected.contains(&c.id)).cloned();
        let Some(clip) = first else { return self.project_panel(ui) };
        let count = self.selected.len();
        look::title(ui, "Clip");
        let tint = self.tint(clip.media);
        let name = if count > 1 { format!("{count} clips") } else { self.media(clip.media).map_or(String::new(), |m| m.name.clone()) };
        ui.add(egui::Label::new(RichText::new(name).font(look::bold(13.5)).color(tint.bright)).truncate());
        let len = self.end_of(&clip) - clip.at;
        if count == 1 {
            ui.weak(format!("Starts at {} · lasts {}", clock(self.seconds(clip.at)), clock(self.seconds(len))));
        }
        ui.add_space(2.0);
        let mut matched = clip.matched;
        let hint = "On: bends this song to the speed and key of the mix, so it can play along with other songs. Off: it plays as recorded";
        if look::pill(ui, "Match the mix", &mut matched, look::ACCENT).on_hover_text(hint).clicked() {
            let ids = self.selected.clone();
            self.set_matched(&ids, matched);
            return;
        }
        if let Some(speed) = describe_speed(self.speed(&clip)) {
            ui.label(format!("Plays {speed} than recorded, to match {:.0} BPM.", self.tempo()));
            if ui.button("Match the mix to this song").on_hover_text("Plays this song at its own speed and in its own key. Other matched clips follow it").clicked() {
                self.follow_song(clip.media);
            }
        }
        let mut new = clip.clone();
        ui.add_space(4.0);
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.horizontal_wrapped(|ui| {
            for (part, on) in Part::ALL.into_iter().zip(&mut new.stems) {
                if self.loaded(clip.media).is_none_or(|l| l.song.has(part.stem())) {
                    look::pill(ui, stem_name(part), on, tint.bright).on_hover_text(stem_hint(part));
                }
            }
        });
        ui.add_space(4.0);
        ui.spacing_mut().slider_width = 100.0;
        let beat = self.seconds(1.0) as f32;
        egui::Grid::new("clip settings").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            let label = ui.label("Volume");
            ui.add(egui::Slider::new(&mut new.volume, -30.0..=12.0).suffix(" dB").fixed_decimals(1)).labelled_by(label.id);
            ui.end_row();
            let most = (len as f32).min(32.0);
            for (text, fade) in [("Fade in", &mut new.fade_in), ("Fade out", &mut new.fade_out)] {
                let label = ui.label(text);
                let mut seconds = *fade * beat;
                if ui.add(egui::Slider::new(&mut seconds, 0.0..=most * beat).suffix(" s").fixed_decimals(1)).labelled_by(label.id).changed() {
                    *fade = seconds / beat;
                }
                ui.end_row();
            }
        });
        // Only what was changed goes to the rest of the selection.
        for c in self.project.edit.clips.iter_mut().filter(|c| self.selected.contains(&c.id)) {
            for i in 0..4 {
                if new.stems[i] != clip.stems[i] {
                    c.stems[i] = new.stems[i];
                }
            }
            if new.volume != clip.volume {
                c.volume = new.volume;
            }
            if new.fade_in != clip.fade_in {
                c.fade_in = new.fade_in;
            }
            if new.fade_out != clip.fade_out {
                c.fade_out = new.fade_out;
            }
        }
    }

    fn project_panel(&mut self, ui: &mut egui::Ui) {
        look::title(ui, "Project");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let label = ui.label("Tempo");
            let mut tempo = self.tempo();
            let field = egui::DragValue::new(&mut tempo).range(40.0..=220.0).speed(0.5).max_decimals(1).suffix(" BPM").update_while_editing(false);
            if ui.add(field).labelled_by(label.id).changed() {
                self.set_tempo(tempo);
            }
        });
        if self.project.edit.tempo.is_none() {
            ui.weak("The first song you place sets this.");
        }
        ui.add_space(4.0);
        look::pill(ui, "Match keys", &mut self.project.edit.match_keys, look::ACCENT).on_hover_text("Shift every song to the project's key, so they sound right together");
        if let (Some(key), true) = (self.project.edit.key, self.project.edit.match_keys) {
            ui.weak(format!("Every song is shifted to suit {key}."));
        }
        ui.add_space(8.0);
        ui.add(egui::Label::new(RichText::new("Click a clip on the timeline to change its volume, fades and pieces.").color(look::DIM)).selectable(false));
    }

    // Between the panels and the timeline

    fn tools(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (tool, glyph, label) in [(Tool::Select, icon::POINTER, "Select and move (V)"), (Tool::Razor, icon::CUT, "Razor: click a clip to cut it (C)"), (Tool::Mark, icon::MARK, "Mark parts to cut out (X)")] {
                if look::icon_toggle(ui, glyph, label, self.tool == tool).clicked() {
                    self.tool = tool;
                }
            }
            if look::icon_button(ui, icon::FLAG, "Drop a marker at the playhead (M)").clicked() {
                self.run(Command::DropMarker);
            }
            ui.separator();
            let label = if self.snap_bars { "Snap to bars" } else { "Snap to beats" };
            let mut bars = self.snap_bars;
            if look::pill(ui, label, &mut bars, look::ACCENT).on_hover_text("Bars keep everything lined up. Switch to beats to cut finer").clicked() {
                self.snap_bars = bars;
            }
            let marks = self.project.edit.marks.len();
            if marks > 0 {
                let button = egui::Button::new(RichText::new(format!("Cut out {marks} marked")).color(Color32::WHITE)).fill(look::MARKED.gamma_multiply(0.75));
                if ui.add(button).on_hover_text("Removes what's marked and closes the gaps (Enter)").clicked() {
                    self.run(Command::CutOut);
                }
                let more = look::icon_button(ui, icon::MORE, "More for marks");
                egui::Popup::menu(&more).show(|ui| commands(self, ui, &[Command::CutOut, Command::CutOutSilent, Command::ClearMarks]));
            }
            // In the middle whatever is on either side.
            let middle = ui.max_rect().center().x - 95.0;
            ui.add_space((middle - ui.cursor().left()).max(8.0));
            if look::icon_button(ui, icon::START, "Back to the start (Home)").clicked() {
                self.move_playhead(0.0);
                self.scroll.x = 0.0;
            }
            let mix = self.player.position().is_some_and(|(w, _)| w == What::Mix);
            let any = !self.project.edit.clips.is_empty();
            if look::play_button(ui, mix, self.play_when_ready, any || mix).on_hover_text("Play or stop (Space)").clicked() {
                if any && !mix && !self.play_when_ready {
                    self.player.stop();
                }
                self.on_top = false;
                self.play_or_stop();
            }
            ui.add_space(4.0);
            ui.label(RichText::new(clock(self.seconds(self.playhead))).font(look::bold(18.0)));
            ui.weak(format!("/ {}", clock(self.seconds(self.end()))));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let level = self.player.peak();
                self.meter = level.max(self.meter * 0.86);
                look::meter(ui, self.meter);
                ui.separator();
                if look::icon_button(ui, icon::FIT, "Show the whole mix").clicked() {
                    self.zoom_to_fit();
                }
                let across = (self.playhead as f32 * self.zoom - self.scroll.x).clamp(0.0, self.view.x);
                if look::icon_button(ui, icon::ZOOM_IN, "Zoom in (Ctrl+wheel)").clicked() {
                    self.zoom_by(1.5, across);
                }
                if look::icon_button(ui, icon::ZOOM_OUT, "Zoom out (Ctrl+wheel)").clicked() {
                    self.zoom_by(1.0 / 1.5, across);
                }
            });
        });
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            let busy = self.saving || self.arranging || self.engine.missing > 0;
            if busy {
                ui.add(egui::Spinner::new().size(13.0));
            }
            let (text, color) = if let Some((text, bad)) = &self.message {
                (text.clone(), if *bad { ui.visuals().error_fg_color } else { look::TEXT })
            } else if self.arranging {
                ("Working out the mix…".into(), look::TEXT)
            } else if self.engine.missing > 0 {
                ("Getting the sound ready…".into(), look::DIM)
            } else if self.mark_from.is_some() || self.top.cut_from.is_some() {
                ("Cutting from here. Press O where the part to cut out ends, or Esc to cancel.".into(), look::TEXT)
            } else if self.tool == Tool::Mark {
                ("Drag over what to cut out: on a track for just that one, or on the times above for all. Click a mark to remove it. Enter cuts.".into(), look::DIM)
            } else if self.tool == Tool::Razor {
                ("Click a clip to cut it. Press V to go back to moving clips.".into(), look::DIM)
            } else if self.project.edit.clips.is_empty() {
                (String::new(), look::DIM)
            } else {
                ("Drag clips to move them, or their ends to trim. Alt-drag copies. S splits at the playhead. M drops a marker. I and O mark a part to cut out.".into(), look::DIM)
            };
            ui.add(egui::Label::new(RichText::new(text).size(12.5).color(color)).truncate());
        });
    }

    fn save_as_dialog(&mut self, ctx: egui::Context) {
        let Some(mut to) = self.save_as.take() else { return };
        let (mut go, mut cancel) = (false, false);
        let shown = egui::Modal::new(egui::Id::unique("save as")).show(&ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new("Save as").font(look::bold(18.0)));
            ui.weak(format!("Makes a new project with its own copy of the songs, and opens it. {} stays as it is now.", self.name()));
            ui.add_space(8.0);
            ui.add_enabled_ui(!to.copying, |ui| {
                let field = ui.add(egui::TextEdit::singleline(&mut to.name).desired_width(f32::INFINITY).margin(Margin::symmetric(8, 6)));
                field.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "New name"));
                go = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    if ui.link("Change…").clicked()
                        && let Some(folder) = rfd::FileDialog::new().set_title("Where to keep the new project").set_directory(&to.folder).pick_folder()
                    {
                        to.folder = folder;
                    }
                    ui.add(egui::Label::new(RichText::new(format!("In {}", to.folder.display())).size(12.0).color(look::DIM)).truncate());
                });
            });
            if let Some(problem) = &to.problem {
                ui.colored_label(ui.visuals().error_fg_color, problem);
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if to.copying {
                    ui.spinner();
                    ui.label("Copying the songs…");
                    return;
                }
                let button = egui::Button::new(RichText::new("Save copy").color(Color32::WHITE)).fill(look::ACCENT);
                go |= ui.add_enabled(!to.name.trim().is_empty(), button).clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        // It can't be stopped part way through copying.
        if to.copying || !cancel && !shown.should_close() || go {
            go &= !to.copying && !to.name.trim().is_empty();
            self.save_as = Some(to);
            if go {
                self.start_save_as();
            }
        }
    }

    fn auto_dialog(&mut self, ctx: egui::Context) {
        let Some(mut auto) = self.auto.take() else { return };
        let songs = self.whole_songs();
        let (mut go, mut cancel) = (false, false);
        let shown = egui::Modal::new(egui::Id::unique("auto mix")).show(&ctx, |ui| {
            ui.set_width(420.0);
            ui.label(RichText::new(if auto.blend { "Blend two songs" } else { "Make a mashup" }).font(look::bold(18.0)));
            ui.weak(if auto.blend {
                "Weaves two whole songs together: sometimes one alone, sometimes over the other's drums, and both at once where their chords agree."
            } else {
                "Layers the drums of one song under the tune of another, then swaps, in rounds of about 36 bars."
            });
            ui.weak("It goes on the timeline as clips you can change.");
            ui.add_space(8.0);
            for id in songs {
                let place = auto.picks.iter().position(|p| *p == id);
                let name = self.media(id).map_or(String::new(), |m| m.name.clone());
                let mut on = place.is_some();
                if look::pill(ui, &place.map_or(name.clone(), |p| format!("{}. {name}", p + 1)), &mut on, self.tint(id).bright).clicked() {
                    match place {
                        Some(_) => auto.picks.retain(|p| *p != id),
                        None => {
                            if auto.blend && auto.picks.len() == 2 {
                                auto.picks.pop();
                            }
                            auto.picks.push(id);
                        }
                    }
                }
            }
            ui.add_space(8.0);
            if !auto.blend {
                ui.horizontal(|ui| {
                    let label = ui.label("Rounds");
                    ui.add(egui::DragValue::new(&mut auto.rounds).range(1..=16)).labelled_by(label.id);
                });
            }
            look::pill(ui, "Keep the singing", &mut auto.vocals, look::ACCENT);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let enough = if auto.blend { auto.picks.len() == 2 } else { auto.picks.len() >= 2 };
                go = ui.add_enabled(enough, egui::Button::new(RichText::new("Create").color(Color32::WHITE)).fill(look::ACCENT)).clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if go {
            self.arrange(auto);
        } else if !cancel && !shown.should_close() {
            self.auto = Some(auto);
        }
    }
}
