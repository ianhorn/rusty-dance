//! The rusty-dance window: piecemeal, mashup and blend, with songs you can
//! hear and parts you choose on their waveforms.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod player;
mod wave;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use eframe::egui::{self, RichText};
use rusty_dance::{
    audio::{self, Audio, RATE},
    make::{self, Made, Sound, clock},
    piece::parse_time,
    song::Song,
};

use player::{Player, Track, What};
use wave::Peaks;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("rusty-dance")
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([760.0, 480.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("rusty-dance", options, Box::new(|cc| {
        // Always dark, whatever Windows is set to.
        cc.egui_ctx.set_theme(egui::Theme::Dark);
        // The stock dark theme's text is a dim grey.
        cc.egui_ctx.style_mut_of(egui::Theme::Dark, |style| {
            style.visuals.widgets.noninteractive.fg_stroke.color = egui::Color32::from_gray(205);
            style.visuals.widgets.inactive.fg_stroke.color = egui::Color32::from_gray(225);
        });
        Ok(Box::new(App::new(&cc.egui_ctx)))
    }))
}

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

const MUSIC: [&str; 9] = ["mp3", "m4a", "aac", "flac", "ogg", "opus", "wav", "wma", "mp4"];

/// A song as loaded: split and analysed, and its sound without the voice.
struct Loaded {
    song: Song,
    track: Track,
    peaks: Peaks,
}

enum State {
    Waiting,
    Preparing(Instant),
    Ready(Arc<Loaded>),
    Failed(String),
}

struct Entry {
    id: u64,
    path: PathBuf,
    name: String,
    state: State,
}

impl Entry {
    fn ready(&self) -> Option<&Arc<Loaded>> {
        match &self.state {
            State::Ready(l) => Some(l),
            _ => None,
        }
    }
}

/// A mix as made, to hear and save.
struct Mix {
    mode: Mode,
    lines: Vec<String>,
    track: Track,
    peaks: Peaks,
    took: Duration,
}

enum Msg {
    Preparing(u64),
    Loaded(u64, Result<Arc<Loaded>, String>),
    Made(Result<(Mode, Made), String>),
    Saved(Result<PathBuf, String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Piece,
    Mashup,
    Blend,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Mode::Piece => "piece",
            Mode::Mashup => "mashup",
            Mode::Blend => "blend",
        }
    }
}

/// A stretch of a song in a piecemeal mix, as the boxes show it.
struct Part {
    song: u64,
    from: f64,
    to: f64,
    from_text: String,
    to_text: String,
}

impl Part {
    fn new(song: u64, from: f64, to: f64) -> Part {
        Part { song, from, to, from_text: clock(from), to_text: clock(to) }
    }

    fn set(&mut self, from: f64, to: f64) {
        (self.from, self.to) = (from, to);
        (self.from_text, self.to_text) = (clock(from), clock(to));
    }
}

struct App {
    songs: Vec<Entry>,
    next_id: u64,
    load: mpsc::Sender<(u64, PathBuf)>,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    ctx: egui::Context,

    mode: Mode,
    parts: Vec<Part>,
    mashup: Vec<u64>,
    rounds: Option<usize>,
    blend: [Option<u64>; 2],
    vocals: bool,
    bpm: Option<f64>,
    key_match: bool,

    making: Option<(Mode, Instant)>,
    saving: bool,
    mix: Option<Mix>,
    message: Option<(String, bool)>,
    player: Player,
}

impl App {
    fn new(ctx: &egui::Context) -> App {
        let (tx, rx) = mpsc::channel();
        let (load, queue) = mpsc::channel::<(u64, PathBuf)>();
        // One song at a time: splitting uses the whole graphics card.
        let (to_app, repaint) = (tx.clone(), ctx.clone());
        let loader = std::thread::Builder::new().name("loader".into()).spawn(move || {
            for (id, path) in queue {
                let _ = to_app.send(Msg::Preparing(id));
                repaint.request_repaint();
                let _ = to_app.send(Msg::Loaded(id, load_song(&path).map(Arc::new)));
                repaint.request_repaint();
            }
        });
        let mut app = App {
            songs: Vec::new(),
            next_id: 1,
            load,
            tx,
            rx,
            ctx: ctx.clone(),
            mode: Mode::Piece,
            parts: Vec::new(),
            mashup: Vec::new(),
            rounds: None,
            blend: [None, None],
            vocals: false,
            bpm: None,
            key_match: true,
            making: None,
            saving: false,
            mix: None,
            message: None,
            player: Player::default(),
        };
        if let Err(e) = loader {
            app.message = Some((format!("can't start loading songs: {e}"), true));
        }
        // Songs named on the command line are added at the start.
        app.add_songs(std::env::args_os().skip(1).map(PathBuf::from));
        app
    }

    fn add_songs(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if self.songs.iter().any(|e| e.path == path) {
                continue;
            }
            let music = path.extension().and_then(|e| e.to_str()).is_some_and(|e| MUSIC.contains(&e.to_lowercase().as_str()));
            if !music {
                self.message = Some((format!("{} isn't a music file this can read", path.display()), true));
                continue;
            }
            let id = self.next_id;
            self.next_id += 1;
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let state = match self.load.send((id, path.clone())) {
                Ok(()) => State::Waiting,
                Err(_) => State::Failed("the loader has stopped; restart the program".into()),
            };
            self.songs.push(Entry { id, path, name, state });
        }
    }

    fn remove_song(&mut self, id: u64) {
        if self.player.is_playing(What::Song(id)) {
            self.player.stop();
        }
        self.songs.retain(|e| e.id != id);
        self.parts.retain(|p| p.song != id);
        self.mashup.retain(|s| *s != id);
        for b in &mut self.blend {
            if *b == Some(id) {
                *b = None;
            }
        }
    }

    fn loaded(&self, id: u64) -> Option<&Arc<Loaded>> {
        self.songs.iter().find(|e| e.id == id).and_then(Entry::ready)
    }

    fn name(&self, id: u64) -> &str {
        self.songs.iter().find(|e| e.id == id).map_or("?", |e| e.name.as_str())
    }

    fn ready_ids(&self) -> Vec<u64> {
        self.songs.iter().filter(|e| e.ready().is_some()).map(|e| e.id).collect()
    }

    fn play(&mut self, what: What, track: &Track, from: f64, to: f64) {
        if let Err(e) = self.player.play(what, track, from, to) {
            self.message = Some((e, true));
        }
    }

    fn take_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Preparing(id) => {
                    if let Some(e) = self.songs.iter_mut().find(|e| e.id == id) {
                        e.state = State::Preparing(Instant::now());
                    }
                }
                Msg::Loaded(id, result) => {
                    let Some(e) = self.songs.iter_mut().find(|e| e.id == id) else { continue };
                    e.state = match result {
                        Ok(loaded) => State::Ready(loaded),
                        Err(why) => State::Failed(why),
                    };
                }
                Msg::Made(result) => {
                    let took = self.making.take().map(|(_, at)| at.elapsed()).unwrap_or_default();
                    match result {
                        Ok((mode, made)) => {
                            self.player.stop();
                            let peaks = Peaks::of(&made.samples);
                            let track = Track { samples: made.samples.into(), channels: 2, rate: RATE };
                            self.mix = Some(Mix { mode, lines: made.lines, track, peaks, took });
                            self.message = None;
                        }
                        Err(why) => self.message = Some((why, true)),
                    }
                }
                Msg::Saved(result) => {
                    self.saving = false;
                    self.message = Some(match result {
                        Ok(path) => (format!("Saved {}", path.display()), false),
                        Err(why) => (why, true),
                    });
                }
            }
        }
    }

    /// Starts making the mix the current tab describes.
    fn make(&mut self) {
        let sound = Sound { bpm: self.bpm, key_match: self.key_match };
        let (mode, vocals) = (self.mode, self.vocals);
        let job: Box<dyn FnOnce() -> anyhow::Result<Made> + Send> = match mode {
            Mode::Piece => {
                let mut ids: Vec<u64> = Vec::new();
                for p in &self.parts {
                    if !ids.contains(&p.song) {
                        ids.push(p.song);
                    }
                }
                let Some(songs) = ids.iter().map(|id| self.loaded(*id).map(|l| l.song.clone())).collect::<Option<Vec<_>>>() else {
                    self.message = Some(("wait for every song to be ready".into(), true));
                    return;
                };
                let wanted: Vec<_> = self
                    .parts
                    .iter()
                    .map(|p| {
                        let index = ids.iter().position(|id| *id == p.song).unwrap_or(0);
                        let whole = self.loaded(p.song).map_or(f64::MAX, |l| l.song.beats.duration);
                        (index, Some(p.from), (p.to < whole - 0.05).then_some(p.to))
                    })
                    .collect();
                Box::new(move || make::piece(&songs, &wanted, &sound))
            }
            Mode::Mashup => {
                let songs: Vec<Song> = self.mashup.iter().filter_map(|id| self.loaded(*id)).map(|l| l.song.clone()).collect();
                let rounds = self.rounds.unwrap_or(songs.len());
                Box::new(move || make::mashup(&songs, rounds, vocals, &sound))
            }
            Mode::Blend => {
                let [Some(a), Some(b)] = self.blend.map(|id| id.and_then(|id| self.loaded(id)).map(|l| l.song.clone())) else {
                    self.message = Some(("choose two songs to blend".into(), true));
                    return;
                };
                Box::new(move || make::blend([a, b], vocals, &sound))
            }
        };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let started = std::thread::Builder::new().name("mixer".into()).spawn(move || {
            let result = job().map(|made| (mode, made)).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Made(result));
            ctx.request_repaint();
        });
        match started {
            Ok(_) => {
                self.making = Some((mode, Instant::now()));
                self.message = None;
            }
            Err(e) => self.message = Some((format!("can't start mixing: {e}"), true)),
        }
    }

    fn save_mix(&mut self) {
        let Some(mix) = &self.mix else { return };
        let (name, samples) = (mix.mode.name().to_string(), mix.track.samples.clone());
        self.save(&root().join("out"), &name, samples);
    }

    fn save_without_voice(&mut self, id: u64) {
        let Some(l) = self.loaded(id) else { return };
        let (name, samples) = (format!("{} (instrumental)", l.song.name), l.track.samples.clone());
        self.save(&root().join("out").join("instrumentals"), &name, samples);
    }

    /// Asks where to save, then saves in the background.
    fn save(&mut self, folder: &Path, name: &str, samples: Arc<[f32]>) {
        // The dialog ignores a folder that isn't there; it just opens elsewhere.
        let _ = std::fs::create_dir_all(folder);
        let Some(path) = rfd::FileDialog::new()
            .set_directory(folder)
            .set_file_name(format!("{name}.mp3"))
            .add_filter("MP3", &["mp3"])
            .add_filter("WAV (full quality)", &["wav"])
            .save_file()
        else {
            return;
        };
        let path = if path.extension().is_none() { path.with_extension("mp3") } else { path };
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let started = std::thread::Builder::new().name("saver".into()).spawn(move || {
            let audio = Audio { samples: samples.to_vec(), channels: 2, rate: RATE };
            let result = audio::save(&path, &audio).map(|()| path).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Saved(result));
            ctx.request_repaint();
        });
        match started {
            Ok(_) => {
                self.saving = true;
                self.message = Some(("Saving…".into(), false));
            }
            Err(e) => self.message = Some((format!("can't start saving: {e}"), true)),
        }
    }

    fn song_list(&mut self, ui: &mut egui::Ui) {
        ui.heading("Songs");
        ui.horizontal(|ui| {
            if ui.button("Add songs…").clicked() {
                let start = root().join("song-downloads");
                let mut dialog = rfd::FileDialog::new().add_filter("Music", &MUSIC);
                if start.is_dir() {
                    dialog = dialog.set_directory(start);
                }
                if let Some(paths) = dialog.pick_files() {
                    self.add_songs(paths);
                }
            }
            ui.weak("or drop them here");
        });
        ui.separator();
        if self.songs.is_empty() {
            ui.weak("The first time a song is used it's split into drums, bass, tune and voice, which takes a minute or so. After that it's quick.");
        }
        let mut remove = None;
        let mut play = None;
        let mut save = None;
        egui::ScrollArea::vertical().auto_shrink([false, true]).show(ui, |ui| {
            for e in &self.songs {
                ui.horizontal(|ui| {
                    if ui.small_button("✕").on_hover_text("Remove from the list").clicked() {
                        remove = Some(e.id);
                    }
                    if let Some(l) = e.ready() {
                        let playing = self.player.is_playing(What::Song(e.id));
                        let label = if playing { "■" } else { "▶" };
                        if ui.small_button(label).on_hover_text(if playing { "Stop" } else { "Play without the voice" }).clicked() {
                            play = Some((e.id, playing, l.clone()));
                        }
                    }
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(RichText::new(&e.name).strong()).truncate()).on_hover_text(e.path.display().to_string());
                        match &e.state {
                            State::Waiting => {
                                ui.weak("waiting its turn");
                            }
                            State::Preparing(since) => {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.weak(format!("splitting… {}s", since.elapsed().as_secs()));
                                });
                            }
                            State::Ready(l) => {
                                ui.weak(format!("{:.0} BPM · {} · {}", l.song.bpm, l.song.key, clock(l.song.beats.duration)));
                                let button = egui::Button::new("Save without voice…").small();
                                if ui.add_enabled(!self.saving, button).on_hover_text("Save the whole song, voice removed, as MP3 or WAV").clicked() {
                                    save = Some(e.id);
                                }
                            }
                            State::Failed(why) => {
                                ui.colored_label(ui.visuals().error_fg_color, why).on_hover_text(why);
                            }
                        }
                    });
                });
                ui.add_space(4.0);
            }
        });
        if let Some(id) = remove {
            self.remove_song(id);
        }
        if let Some(id) = save {
            self.save_without_voice(id);
        }
        if let Some((id, playing, l)) = play {
            if playing {
                self.player.stop();
            } else {
                self.play(What::Song(id), &l.track, 0.0, f64::MAX);
            }
        }
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let mut auto = self.bpm.is_none();
            if ui.checkbox(&mut auto, "Tempo of the fastest song").changed() {
                self.bpm = if auto { None } else { Some(self.fastest().unwrap_or(120.0)) };
            }
            if let Some(bpm) = &mut self.bpm {
                ui.add(egui::DragValue::new(bpm).range(40.0..=220.0).speed(0.5).suffix(" BPM"));
            }
            ui.separator();
            ui.checkbox(&mut self.key_match, "Match keys").on_hover_text("Shift every song to the key of the first");
            if self.mode != Mode::Piece {
                ui.separator();
                ui.checkbox(&mut self.vocals, "Keep the singing");
            }
        });
    }

    fn fastest(&self) -> Option<f64> {
        let ids: Vec<u64> = match self.mode {
            Mode::Piece => self.parts.iter().map(|p| p.song).collect(),
            Mode::Mashup => self.mashup.clone(),
            Mode::Blend => self.blend.iter().flatten().copied().collect(),
        };
        ids.iter().filter_map(|id| self.loaded(*id)).map(|l| l.song.bpm.round()).reduce(f64::max)
    }

    /// Why the current tab can't be made yet, if it can't.
    fn not_ready(&self) -> Option<String> {
        match self.mode {
            Mode::Piece if self.parts.is_empty() => Some("Add a part to play".into()),
            Mode::Piece if self.parts.iter().any(|p| self.loaded(p.song).is_none()) => Some("Waiting for songs to be ready".into()),
            Mode::Mashup if self.mashup.len() < 2 => Some("Tick two songs or more".into()),
            Mode::Blend if self.blend.iter().any(Option::is_none) => Some("Choose two songs".into()),
            Mode::Blend if self.blend[0] == self.blend[1] => Some("Choose two different songs".into()),
            _ => None,
        }
    }

    fn song_picker(&self, ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, chosen: &mut Option<u64>, width: f32) {
        let text = chosen.map_or("choose a song".to_string(), |id| self.name(id).to_string());
        egui::ComboBox::from_id_salt(id).width(width).selected_text(text).truncate().show_ui(ui, |ui| {
            for e in self.songs.iter().filter(|e| e.ready().is_some()) {
                ui.selectable_value(chosen, Some(e.id), &e.name);
            }
        });
    }

    fn piece_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Piecemeal");
        ui.weak("Parts play in this order. Drag across a waveform to choose a part; click it to listen from there. Each part moves to the nearest bar line so the beat carries on across joins.");
        ui.add_space(6.0);
        let playing = self.player.position();
        let (mut remove, mut swap, mut play) = (None, None, None);
        let count = self.parts.len();
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ui.available_height() - 40.0).show(ui, |ui| {
            for i in 0..count {
                let song = self.parts[i].song;
                let loaded = self.loaded(song).cloned();
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}.", i + 1)).strong());
                        let mut chosen = Some(song);
                        self.song_picker(ui, ("part song", i), &mut chosen, 260.0);
                        let part = &mut self.parts[i];
                        if let Some(new) = chosen.filter(|c| *c != song)
                            && let Some(l) = self.songs.iter().find(|e| e.id == new).and_then(Entry::ready)
                        {
                            part.song = new;
                            let end = l.song.beats.duration;
                            part.set(part.from.min(end), part.to.min(end));
                        }
                        ui.label("from");
                        let from = ui.add(egui::TextEdit::singleline(&mut part.from_text).desired_width(56.0));
                        ui.label("to");
                        let to = ui.add(egui::TextEdit::singleline(&mut part.to_text).desired_width(56.0));
                        if from.lost_focus() || to.lost_focus() {
                            let end = loaded.as_ref().map_or(f64::MAX, |l| l.song.beats.duration);
                            match (parse_time(part.from_text.trim()), parse_time(part.to_text.trim())) {
                                (Ok(a), Ok(b)) if a < b => part.set(a.min(end), b.min(end)),
                                _ => {
                                    let (a, b) = (part.from, part.to);
                                    part.set(a, b);
                                }
                            }
                        }
                        ui.weak(format!("({})", clock(part.to - part.from)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("✕").on_hover_text("Remove this part").clicked() {
                                remove = Some(i);
                            }
                            if ui.add_enabled(i + 1 < count, egui::Button::new("↓").small()).on_hover_text("Play later").clicked() {
                                swap = Some(i);
                            }
                            if ui.add_enabled(i > 0, egui::Button::new("↑").small()).on_hover_text("Play earlier").clicked() {
                                swap = Some(i - 1);
                            }
                            if loaded.is_some() && ui.small_button("▶ part").on_hover_text("Listen to this part").clicked() {
                                play = Some((song, part.from, part.to));
                            }
                        });
                    });
                    match &loaded {
                        Some(l) => {
                            let here = playing.and_then(|(w, t)| (w == What::Song(song)).then_some(t));
                            let part = &self.parts[i];
                            let picked = wave::show(ui, &l.peaks, l.track.seconds(), Some((part.from, part.to)), here, 56.0);
                            if let Some((a, b)) = picked.dragged
                                && b - a > 0.2
                            {
                                self.parts[i].set(a, b);
                            }
                            if let Some(t) = picked.clicked {
                                play = Some((song, t, f64::MAX));
                            }
                        }
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.weak("getting the song ready…");
                            });
                        }
                    }
                });
                ui.add_space(4.0);
            }
        });
        if let Some(i) = remove {
            self.parts.remove(i);
        }
        if let Some(i) = swap {
            self.parts.swap(i, i + 1);
        }
        if let Some((song, from, to)) = play
            && let Some(l) = self.loaded(song).cloned()
        {
            self.play(What::Song(song), &l.track, from, to);
        }
        ui.horizontal(|ui| {
            let ready = self.ready_ids();
            ui.add_enabled_ui(!ready.is_empty(), |ui| {
                ui.menu_button("+ Add a part", |ui| {
                    for id in &ready {
                        if ui.button(self.name(*id).to_string()).clicked() {
                            let end = self.loaded(*id).map_or(30.0, |l| l.song.beats.duration);
                            // Following on from the last part of the same song.
                            let from = self.parts.iter().rev().find(|p| p.song == *id).map_or(0.0, |p| p.to).min(end - 1.0).max(0.0);
                            self.parts.push(Part::new(*id, from, (from + 30.0).min(end)));
                            ui.close();
                        }
                    }
                });
            });
            if ready.is_empty() {
                ui.weak("Songs appear here once they're ready.");
            }
        });
    }

    fn mashup_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Mashup");
        ui.weak("Layers the drums of one song under the tune of another, then swaps, in rounds of about 36 bars.");
        ui.add_space(6.0);
        ui.label("Songs to layer, in order:");
        let ready = self.ready_ids();
        if ready.is_empty() {
            ui.weak("Songs appear here once they're ready.");
        }
        for id in ready {
            let mut on = self.mashup.contains(&id);
            if ui.checkbox(&mut on, self.name(id).to_string()).changed() {
                if on {
                    self.mashup.push(id);
                } else {
                    self.mashup.retain(|s| *s != id);
                }
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let mut auto = self.rounds.is_none();
            if ui.checkbox(&mut auto, "One round per song").changed() {
                self.rounds = if auto { None } else { Some(self.mashup.len().max(2)) };
            }
            if let Some(rounds) = &mut self.rounds {
                ui.add(egui::DragValue::new(rounds).range(1..=16).suffix(" rounds"));
            }
        });
    }

    fn blend_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Blend");
        ui.weak("Plays two whole songs woven together: sometimes one alone, sometimes one over the other's drums, and both at once where their chords agree. The longer song starts.");
        ui.add_space(6.0);
        let mut blend = self.blend;
        egui::Grid::new("blend").num_columns(2).spacing([8.0, 8.0]).show(ui, |ui| {
            ui.label("One song");
            self.song_picker(ui, "blend 0", &mut blend[0], 320.0);
            ui.end_row();
            ui.label("The other");
            self.song_picker(ui, "blend 1", &mut blend[1], 320.0);
            ui.end_row();
        });
        self.blend = blend;
    }

    fn result(&mut self, ui: &mut egui::Ui) {
        self.settings(ui);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let why = self.not_ready();
            let busy = self.making.is_some();
            let label = format!("Make the {}", self.mode.name());
            let button = ui.add_enabled(why.is_none() && !busy, egui::Button::new(RichText::new(label).strong()).min_size([150.0, 28.0].into()));
            if let Some(why) = &why {
                button.on_disabled_hover_text(why);
            } else if button.clicked() {
                self.make();
            }
            if let Some((mode, since)) = self.making {
                ui.spinner();
                ui.label(format!("Making the {}… {}s", mode.name(), since.elapsed().as_secs()));
            } else if let Some(why) = why {
                ui.weak(why);
            }
            if let Some((text, error)) = &self.message {
                if *error {
                    ui.colored_label(ui.visuals().error_fg_color, text);
                } else {
                    ui.label(text);
                }
            }
        });
        let Some(mix) = &self.mix else { return };
        ui.add_space(4.0);
        let playing = self.player.position().and_then(|(w, t)| (w == What::Mix).then_some(t));
        let (track, seconds) = (mix.track.clone(), mix.track.seconds());
        let mut action = None;
        ui.horizontal(|ui| {
            let label = if playing.is_some() { "■ Stop" } else { "▶ Play" };
            if ui.button(label).clicked() {
                action = Some(if playing.is_some() { None } else { Some(0.0) });
            }
            ui.label(format!("{} / {}", clock(playing.unwrap_or(0.0)), clock(seconds)));
            ui.weak(format!("the {}, made in {}s", mix.mode.name(), mix.took.as_secs()));
            if ui.add_enabled(!self.saving, egui::Button::new("Save…")).clicked() {
                action = Some(Some(-1.0));
            }
            if self.saving {
                ui.spinner();
            }
        });
        let picked = wave::show(ui, &mix.peaks, seconds, None, playing, 64.0);
        if let Some(t) = picked.clicked {
            action = Some(Some(t));
        }
        egui::CollapsingHeader::new("What plays when").show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(140.0).show(ui, |ui| {
                for line in &mix.lines {
                    ui.monospace(line);
                }
            });
        });
        match action {
            Some(None) => self.player.stop(),
            Some(Some(t)) if t < 0.0 => self.save_mix(),
            Some(Some(t)) => self.play(What::Mix, &track, t, f64::MAX),
            None => {}
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.take_messages();
        let dropped: Vec<PathBuf> = ui.ctx().input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if !dropped.is_empty() {
            self.add_songs(dropped);
        }

        egui::Panel::top("tabs").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("rusty-dance").strong().size(16.0));
                ui.separator();
                for (mode, label) in [(Mode::Piece, "Piecemeal"), (Mode::Mashup, "Mashup"), (Mode::Blend, "Blend")] {
                    ui.selectable_value(&mut self.mode, mode, RichText::new(label).size(15.0));
                }
            });
        });
        egui::Panel::left("songs").default_size(300.0).show(ui, |ui| self.song_list(ui));
        egui::Panel::bottom("result").resizable(false).show(ui, |ui| {
            ui.add_space(6.0);
            self.result(ui);
            ui.add_space(6.0);
        });
        egui::CentralPanel::default().show(ui, |ui| match self.mode {
            Mode::Piece => self.piece_tab(ui),
            Mode::Mashup => self.mashup_tab(ui),
            Mode::Blend => self.blend_tab(ui),
        });

        // Keep the playhead and the timers moving.
        let busy = self.making.is_some() || self.songs.iter().any(|e| matches!(e.state, State::Preparing(_)));
        if self.player.position().is_some() || busy {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
    }
}

/// Splits and analyses a song (or takes that from the cache), and puts it back
/// together without the voice to listen to.
fn load_song(path: &Path) -> Result<Loaded, String> {
    let song = Song::load(path, root()).map_err(|e| format!("{e:#}"))?;
    let samples = song.instrumental().map_err(|e| format!("{e:#}"))?;
    let peaks = Peaks::of(&samples);
    let track = Track { samples: samples.into(), channels: 2, rate: RATE };
    Ok(Loaded { song, track, peaks })
}
