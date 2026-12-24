//! An open project: everything in it, what's playing, and the commands that
//! change it. The panels and the timeline draw it.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use eframe::egui::{self, Key, Modifiers, Vec2};
use rusty_mixer::{
    audio::{self, Audio, RATE},
    blend, grid,
    live::Score,
    piece,
    plan::{self, Part},
    song::Song,
};

use crate::{
    edit::{self, Clip, Edit, Media, Step, Stems, Track as Lane},
    engine::{self, Engine, Sound, Span},
    look, player::{Player, Track, What},
    project::{self, Loaded, Project},
    root,
};

pub enum State {
    Waiting,
    Preparing(Instant),
    Ready(Arc<Loaded>),
    Failed(String),
}

enum Msg {
    Preparing(u64),
    Loaded(u64, Result<Arc<Loaded>, String>),
    Heard(u64, Stems, Result<Track, String>),
    Arranged(Result<Vec<Placed>, String>),
    Saved(Result<String, String>),
}

/// A piece of a song placed by an automatic mix.
struct Placed {
    media: u64,
    part: Part,
    first: usize,
    beats: usize,
    at: usize,
    volume: f32,
}

/// What the source panel shows: a song, or some of its pieces. Also what's
/// carried when dragging from there or the media list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    pub media: u64,
    pub stems: Stems,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Razor,
}

/// Which bit of a clip is being dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    Whole,
    Start,
    End,
}

/// Clips being dragged, and how everything was before.
pub struct Drag {
    pub grab: Grab,
    pub clip: u64,
    /// Where the mouse went down: beats along, and tracks down.
    pub origin: (f64, f64),
    pub before: Edit,
    pub next_id: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Duplicate,
    Delete,
    CloseGap,
    SelectAll,
    Split,
}

enum Export {
    Mix(PathBuf),
    /// A file for each track, in this folder.
    Tracks(PathBuf),
}

/// The choices for an automatic mix.
pub struct Auto {
    pub blend: bool,
    pub picks: Vec<u64>,
    pub rounds: usize,
    pub vocals: bool,
}

pub struct Desk {
    pub file: PathBuf,
    pub project: Project,
    /// The edit as of the last finished change, and before and after that.
    committed: Edit,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    pub songs: HashMap<u64, State>,

    load: mpsc::Sender<(u64, PathBuf, PathBuf)>,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    ctx: egui::Context,
    pub engine: Engine,
    pub player: Player,

    pub source: Option<Source>,
    /// The last source listened to, to play again at once.
    heard: Option<(Source, Track)>,
    /// A source being fetched, and the seconds of it to play.
    pub fetching: Option<(Source, f64, f64)>,
    pub folded: Vec<u64>,

    pub selected: Vec<u64>,
    clipboard: Vec<Clip>,
    pub tool: Tool,
    pub snap_bars: bool,
    /// Points across for each beat.
    pub zoom: f32,
    pub scroll: Vec2,
    /// The size of the timeline's view, in points.
    pub view: Vec2,
    /// In beats.
    pub playhead: f64,
    pub drag: Option<Drag>,
    pub play_when_ready: bool,
    pub meter: f32,

    pub auto: Option<Auto>,
    pub arranging: bool,
    export: Option<Export>,
    pub saving: bool,
    pub message: Option<(String, bool)>,
    message_since: Option<(String, Instant)>,
    /// Go back to the start screen.
    pub leave: bool,
}

impl Desk {
    pub fn open(file: &Path, ctx: &egui::Context) -> anyhow::Result<Desk> {
        let project = Project::open(file)?;
        let (tx, rx) = mpsc::channel();
        let (load, queue) = mpsc::channel::<(u64, PathBuf, PathBuf)>();
        let (to_desk, repaint) = (tx.clone(), ctx.clone());
        std::thread::Builder::new().name("loader".into()).spawn(move || {
            for (id, file, origin) in queue {
                if to_desk.send(Msg::Preparing(id)).is_err() {
                    break; // the project was closed
                }
                repaint.request_repaint();
                let loaded = project::load(&file, &origin, root()).map(Arc::new).map_err(|e| format!("{e:#}"));
                let _ = to_desk.send(Msg::Loaded(id, loaded));
                repaint.request_repaint();
            }
        })?;
        let wake = ctx.clone();
        let mut desk = Desk {
            file: file.to_path_buf(),
            committed: project.edit.clone(),
            project,
            undo: Vec::new(),
            redo: Vec::new(),
            songs: HashMap::new(),
            load,
            tx,
            rx,
            ctx: ctx.clone(),
            engine: Engine::new(move || wake.request_repaint()),
            player: Player::default(),
            source: None,
            heard: None,
            fetching: None,
            folded: Vec::new(),
            selected: Vec::new(),
            clipboard: Vec::new(),
            tool: Tool::Select,
            snap_bars: true,
            zoom: 8.0,
            scroll: Vec2::ZERO,
            view: Vec2::new(800.0, 200.0),
            playhead: 0.0,
            drag: None,
            play_when_ready: false,
            meter: 0.0,
            auto: None,
            arranging: false,
            export: None,
            saving: false,
            message: None,
            message_since: None,
            leave: false,
        };
        let media: Vec<(u64, PathBuf, PathBuf)> = desk.project.edit.media.iter().map(|m| (m.id, desk.dir().join(&m.file), m.origin.clone())).collect();
        for (id, file, origin) in media {
            desk.get_ready(id, file, origin);
        }
        Ok(desk)
    }

    pub fn name(&self) -> String {
        self.file.file_stem().unwrap_or_default().to_string_lossy().into_owned()
    }

    pub fn dir(&self) -> PathBuf {
        self.file.parent().unwrap_or(Path::new(".")).to_path_buf()
    }

    fn new_id(&mut self) -> u64 {
        self.project.next_id += 1;
        self.project.next_id - 1
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), false));
    }

    pub fn complain(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), true));
    }

    // Songs

    pub fn media(&self, id: u64) -> Option<&Media> {
        self.project.edit.media.iter().find(|m| m.id == id)
    }

    pub fn loaded(&self, id: u64) -> Option<&Arc<Loaded>> {
        match self.songs.get(&id)? {
            State::Ready(l) => Some(l),
            _ => None,
        }
    }

    pub fn tint(&self, media: u64) -> look::Tint {
        look::tint(self.media(media).map_or(0, |m| m.color))
    }

    fn get_ready(&mut self, id: u64, file: PathBuf, origin: PathBuf) {
        let sent = self.load.send((id, file, origin));
        let state = if sent.is_ok() { State::Waiting } else { State::Failed("songs can't be loaded; reopen the project".into()) };
        self.songs.insert(id, state);
    }

    pub fn import(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            let music = path.extension().and_then(|e| e.to_str()).is_some_and(|e| crate::MUSIC_FILES.contains(&e.to_lowercase().as_str()));
            if !music {
                self.complain(format!("{} isn't a music file this can read", path.display()));
                continue;
            }
            if let Some(m) = self.project.edit.media.iter().find(|m| m.origin == path) {
                self.message = Some((format!("{} is already in the project", m.name), false));
                continue;
            }
            let taken: Vec<&Path> = self.project.edit.media.iter().map(|m| m.file.as_path()).collect();
            let file = project::place_for(&self.dir(), &path, &taken);
            let id = self.new_id();
            let color = self.project.edit.media.iter().map(|m| m.color + 1).max().unwrap_or(0);
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            self.get_ready(id, self.dir().join(&file), path.clone());
            self.project.edit.media.push(Media { id, name, file, origin: path, color, bpm: None, mark: None });
        }
    }

    pub fn pick_songs(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title("Import songs").add_filter("Music", &crate::MUSIC_FILES);
        let start = root().join("song-downloads");
        if start.is_dir() {
            dialog = dialog.set_directory(start);
        }
        if let Some(paths) = dialog.pick_files() {
            self.import(paths);
        }
    }

    /// Takes a song out of the project. Its files stay in the folder, so this
    /// can be undone.
    pub fn remove_media(&mut self, id: u64) {
        self.project.edit.media.retain(|m| m.id != id);
        self.project.edit.clips.retain(|c| c.media != id);
        if self.source.is_some_and(|s| s.media == id) {
            self.source = None;
        }
    }

    /// Opens the folder with a song's pieces in it.
    pub fn show_files(&mut self, id: u64) {
        let Some(file) = self.media(id).map(|m| self.dir().join(&m.file)) else { return };
        let Some(folder) = file.parent() else { return };
        if let Err(e) = std::process::Command::new("explorer").arg(folder).spawn() {
            self.complain(format!("can't open {}: {e}", folder.display()));
        }
    }

    // Time

    pub fn tempo(&self) -> f64 {
        self.project.edit.tempo.unwrap_or(120.0)
    }

    pub fn seconds(&self, beats: f64) -> f64 {
        beats * 60.0 / self.tempo()
    }

    fn frame(&self) -> usize {
        (self.seconds(self.playhead) * RATE as f64).round() as usize
    }

    /// How a song's beats line up with a mix at this tempo.
    fn step_at(&self, media: u64, tempo: f64) -> Step {
        let bpm = self.media(media).and_then(|m| m.bpm);
        bpm.map_or(Step { song: 1, mix: 1 }, |bpm| Step::of(bpm, tempo))
    }

    pub fn step(&self, media: u64) -> Step {
        self.step_at(media, self.tempo())
    }

    pub fn end_of(&self, clip: &Clip) -> usize {
        clip.end(self.step(clip.media))
    }

    pub fn end(&self) -> usize {
        self.project.edit.clips.iter().map(|c| self.end_of(c)).max().unwrap_or(0)
    }

    pub fn set_tempo(&mut self, tempo: f64) {
        let old = self.tempo();
        let steps: HashMap<u64, (Step, Step)> = self.project.edit.media.iter().map(|m| (m.id, (self.step_at(m.id, old), self.step_at(m.id, tempo)))).collect();
        let both = |c: &Clip| steps.get(&c.media).copied().unwrap_or((Step { song: 1, mix: 1 }, Step { song: 1, mix: 1 }));
        if steps.values().any(|(a, b)| a != b) {
            edit::refit(&mut self.project.edit.clips, |c| both(c).0, |c| both(c).1);
        }
        self.project.edit.tempo = Some(tempo);
        if self.player.position().is_some_and(|(w, _)| w == What::Mix) {
            self.player.jump(self.frame());
        }
    }

    /// The nearest bar or beat, whichever the timeline keeps to.
    pub fn snap(&self, beat: f64) -> f64 {
        let grid = if self.snap_bars { 4.0 } else { 1.0 };
        (beat / grid).round().max(0.0) * grid
    }

    // Clips

    pub fn clip(&self, id: u64) -> Option<&Clip> {
        self.project.edit.clips.iter().find(|c| c.id == id)
    }

    /// The clip a source would make, at the start of the first track.
    pub fn clip_of(&self, source: Source) -> Option<Clip> {
        let song = &self.loaded(source.media)?.song;
        let lines = &self.loaded(source.media)?.lines;
        let tempo = self.project.edit.tempo.unwrap_or(song.bpm.round());
        let per_bar = grid::beats_per_bar(song.bpm, tempo);
        let stems = std::array::from_fn(|i| source.stems[i] && song.has(Part::ALL[i].stem()));
        let (first, beats) = match self.media(source.media)?.mark {
            Some((from, to)) if !self.snap_bars => {
                let all: Vec<usize> = (0..song.beats.beats.len() - 1).collect();
                piece::fit(song, &all, from, to, Step::of(song.bpm, tempo).song)?
            }
            Some((from, to)) => piece::fit(song, lines, from, to, per_bar)?,
            None => piece::fit(song, lines, 0.0, song.beats.duration, per_bar)?,
        };
        let clip = Clip { id: 0, media: source.media, first, beats, stems, at: 0, track: 0, volume: 0.0, fade_in: 0.0, fade_out: 0.0 };
        stems.contains(&true).then_some(clip)
    }

    /// The first song placed sets the project's tempo and key, unless they've
    /// been set. After that they only change if asked to.
    fn settle_sound(&mut self, media: u64) {
        let Some(song) = self.loaded(media).map(|l| (l.song.bpm.round(), l.song.key)) else { return };
        self.project.edit.tempo.get_or_insert(song.0);
        self.project.edit.key.get_or_insert(song.1);
    }

    /// Puts a source on a track, over whatever is there.
    pub fn place(&mut self, source: Source, at: usize, track: usize) {
        let Some(clip) = self.clip_of(source) else {
            self.complain(if source.stems.contains(&true) { "Mark at least one bar of the song to use" } else { "Switch on at least one piece of the song" });
            return;
        };
        self.settle_sound(source.media);
        self.add_tracks(track + 1);
        self.add_clips(vec![Clip { at, track, ..clip }]);
    }

    /// Puts a source at this beat on the first track with room for it.
    pub fn place_free(&mut self, source: Source, at: usize) {
        let Some(clip) = self.clip_of(source) else { return self.place(source, at, 0) };
        let tempo = self.project.edit.tempo.or(self.loaded(source.media).map(|l| l.song.bpm.round())).unwrap_or(120.0);
        let end = at + clip.len(self.step_at(source.media, tempo));
        let free = |t: usize| !self.project.edit.clips.iter().any(|c| c.track == t && c.at < end && self.end_of(c) > at);
        let track = (0..).find(|t| free(*t)).unwrap_or(0);
        self.place(source, at, track);
    }

    /// Adds clips over whatever is there, and selects them.
    fn add_clips(&mut self, clips: Vec<Clip>) {
        self.selected.clear();
        for clip in clips {
            let id = self.new_id();
            self.selected.push(id);
            self.project.edit.clips.push(Clip { id, ..clip });
        }
        self.cover();
    }

    /// Clears whatever is under the selected clips.
    pub fn cover(&mut self) {
        let steps: HashMap<u64, Step> = self.project.edit.media.iter().map(|m| (m.id, self.step(m.id))).collect();
        let step = |c: &Clip| steps.get(&c.media).copied().unwrap_or(Step { song: 1, mix: 1 });
        edit::cover(&mut self.project.edit.clips, &self.selected, step, &mut self.project.next_id);
    }

    pub fn add_tracks(&mut self, count: usize) {
        let tracks = &mut self.project.edit.tracks;
        while tracks.len() < count {
            tracks.push(Lane::new(format!("Track {}", tracks.len() + 1)));
        }
    }

    pub fn remove_track(&mut self, track: usize) {
        let edit = &mut self.project.edit;
        edit.tracks.remove(track);
        edit.clips.retain(|c| c.track != track);
        edit.clips.iter_mut().filter(|c| c.track > track).for_each(|c| c.track -= 1);
    }

    /// Cuts one clip in two.
    pub fn split(&mut self, id: u64, at: f64) -> bool {
        let Some(i) = self.project.edit.clips.iter().position(|c| c.id == id) else { return false };
        let clip = &self.project.edit.clips[i];
        let Some((a, b)) = clip.split(at, self.step(clip.media), self.project.next_id) else { return false };
        self.project.next_id += 1;
        self.project.edit.clips[i] = a;
        self.project.edit.clips.push(b);
        true
    }

    pub fn can(&self, command: Command) -> bool {
        match command {
            Command::Undo => !self.undo.is_empty(),
            Command::Redo => !self.redo.is_empty(),
            Command::Paste => !self.clipboard.is_empty(),
            Command::SelectAll | Command::Split => !self.project.edit.clips.is_empty(),
            _ => !self.selected.is_empty(),
        }
    }

    pub fn run(&mut self, command: Command) {
        if !self.can(command) {
            return;
        }
        let chosen: Vec<Clip> = self.project.edit.clips.iter().filter(|c| self.selected.contains(&c.id)).cloned().collect();
        match command {
            Command::Undo | Command::Redo => {
                let undo = command == Command::Undo;
                let (from, to) = if undo { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
                let Some(edit) = from.pop() else { return };
                to.push(std::mem::replace(&mut self.committed, edit.clone()));
                self.project.edit = edit;
                self.save();
            }
            Command::Copy | Command::Cut => {
                self.clipboard = chosen;
                // Windows only reports a paste if there's something to paste.
                self.ctx.copy_text("rusty-mixer clips".into());
                if command == Command::Copy {
                    return;
                }
                self.run(Command::Delete);
            }
            Command::Paste => {
                let first = self.clipboard.iter().map(|c| c.at).min().unwrap_or(0);
                let at = self.snap(self.playhead) as usize;
                let known = |c: &&Clip| self.media(c.media).is_some();
                let clips: Vec<Clip> = self.clipboard.iter().filter(known).map(|c| Clip { at: c.at - first + at, ..c.clone() }).collect();
                self.add_tracks(clips.iter().map(|c| c.track + 1).max().unwrap_or(0));
                self.add_clips(clips);
            }
            Command::Duplicate => {
                let from = chosen.iter().map(|c| c.at).min().unwrap_or(0);
                let to = chosen.iter().map(|c| self.end_of(c)).max().unwrap_or(0);
                // Straight after if there's room, or else at the end.
                let same = || self.project.edit.clips.iter().filter(|c| chosen.iter().any(|d| d.track == c.track));
                let taken = same().any(|c| c.at < to + to - from && self.end_of(c) > to);
                let at = if taken { same().map(|c| self.end_of(c)).max().unwrap_or(to) } else { to };
                self.add_clips(chosen.iter().map(|c| Clip { at: c.at - from + at, ..c.clone() }).collect());
            }
            Command::Delete | Command::CloseGap => {
                self.project.edit.clips.retain(|c| !self.selected.contains(&c.id));
                if command == Command::CloseGap {
                    let gaps: Vec<(usize, usize, usize)> = chosen.iter().map(|c| (c.track, c.at, self.end_of(c) - c.at)).collect();
                    for c in &mut self.project.edit.clips {
                        c.at -= gaps.iter().filter(|(track, at, _)| *track == c.track && *at < c.at).map(|(_, _, len)| len).sum::<usize>();
                    }
                }
                self.selected.clear();
            }
            Command::SelectAll => self.selected = self.project.edit.clips.iter().map(|c| c.id).collect(),
            Command::Split => {
                // The selected clips at the playhead, or every clip there.
                let at = self.playhead;
                let under = |c: &&Clip| (c.at as f64) < at && at < self.end_of(c) as f64;
                let mut ids: Vec<u64> = chosen.iter().filter(under).map(|c| c.id).collect();
                if ids.is_empty() {
                    ids = self.project.edit.clips.iter().filter(under).map(|c| c.id).collect();
                }
                let cut = ids.into_iter().filter(|id| self.split(*id, at)).count();
                if cut == 0 {
                    self.say("Put the playhead over a clip to split it there");
                }
            }
        }
    }

    /// Once a change is finished, makes it something to undo, and saves it.
    fn commit(&mut self) {
        let edit = &self.project.edit;
        self.selected.retain(|id| edit.clips.iter().any(|c| c.id == *id));
        if self.drag.is_some() || self.project.edit == self.committed || self.ctx.input(|i| i.pointer.any_down()) || self.ctx.text_edit_focused() {
            return;
        }
        self.undo.push(std::mem::replace(&mut self.committed, self.project.edit.clone()));
        self.redo.clear();
        self.save();
    }

    fn save(&mut self) {
        if let Err(e) = self.project.save(&self.file) {
            self.complain(format!("{e:#}"));
        }
    }

    /// Before closing: a change still being typed counts too.
    pub fn close(&mut self) {
        self.player.stop();
        if self.drag.is_none() && self.project.edit != self.committed {
            self.save();
        }
    }

    // Sound

    /// What should be heard: all of it, or one track on its own.
    fn spans(&self, only: Option<usize>) -> Vec<Span> {
        let edit = &self.project.edit;
        let solo = edit.tracks.iter().any(|t| t.solo);
        let mut spans = Vec::new();
        for c in &edit.clips {
            let Some(track) = edit.tracks.get(c.track) else { continue };
            let heard = only.map_or(if solo { track.solo } else { !track.mute }, |t| t == c.track);
            if !heard {
                continue;
            }
            let loaded = self.loaded(c.media);
            let sounds = match loaded {
                Some(l) => Sound::of(&l.song, c.stems),
                // Still being split: these count as missing until it's done.
                None => Part::ALL.into_iter().zip(c.stems).filter(|(_, on)| *on).map(|(p, _)| Sound::Stem(p)).collect(),
            };
            let shift = match (loaded, edit.key) {
                (Some(l), Some(key)) if edit.match_keys => l.song.key.shift_to(&key),
                _ => 0.0,
            };
            for sound in sounds {
                spans.push(Span {
                    media: c.media,
                    sound,
                    first: c.first,
                    beats: c.beats,
                    at: c.at,
                    len: c.len(self.step(c.media)),
                    volume: c.volume + track.volume,
                    fade_in: c.fade_in,
                    fade_out: c.fade_out,
                    shift,
                });
            }
        }
        engine::join(spans)
    }

    /// Keeps the sound up to date with the edit.
    fn update_sound(&mut self) {
        if let Some(why) = self.engine.collect() {
            self.complain(why);
        }
        let (spans, tempo) = (self.spans(None), self.tempo());
        let songs = |id| match self.songs.get(&id) {
            Some(State::Ready(l)) => Some(l.clone()),
            _ => None,
        };
        let steady = self.drag.is_none() && !self.ctx.input(|i| i.pointer.any_down());
        if let Some(score) = self.engine.score(spans, tempo, songs, steady) {
            self.player.set_score(score);
        }
        if self.play_when_ready && self.engine.missing == 0 {
            self.play_when_ready = false;
            self.play();
        }
        if self.export.is_some() && !self.saving {
            self.try_export();
        }
    }

    pub fn play_or_stop(&mut self) {
        if self.play_when_ready || self.fetching.is_some() || self.player.position().is_some() {
            self.play_when_ready = false;
            self.fetching = None;
            self.player.stop();
        } else if self.project.edit.clips.is_empty() {
            match self.source {
                Some(source) => self.listen(source, 0.0),
                None => self.say("Drag a song onto the timeline to start"),
            }
        } else {
            self.play_when_ready = true;
        }
    }

    fn play(&mut self) {
        if self.playhead + 0.1 >= self.end() as f64 {
            self.playhead = 0.0;
        }
        if let Err(e) = self.player.play_mix(self.frame()) {
            self.complain(e);
        }
    }

    pub fn move_playhead(&mut self, beat: f64) {
        self.playhead = beat.max(0.0);
        if self.player.position().is_some_and(|(w, _)| w == What::Mix) {
            self.player.jump(self.frame());
        }
    }

    /// Plays a source by itself, from this second to the end of its mark, or
    /// of the song if that's past the mark.
    pub fn listen(&mut self, source: Source, from: f64) {
        let Some(loaded) = self.loaded(source.media).cloned() else { return };
        let mark = self.media(source.media).and_then(|m| m.mark);
        let to = mark.map_or(f64::MAX, |(_, to)| to);
        let to = if from < to { to } else { f64::MAX };
        self.play_when_ready = false;
        if let Some((_, track)) = self.heard.as_ref().filter(|(s, _)| *s == source) {
            let track = track.clone();
            if let Err(e) = self.player.play(What::Media(source.media), &track, from, to) {
                self.complain(e);
            }
            return;
        }
        if source.stems == [false; 4] {
            return self.complain("Switch on at least one piece to hear it");
        }
        self.player.stop();
        self.fetching = Some((source, from, to));
        self.in_background(move || {
            let track = loaded.sound(source.stems).map(|s| Track { samples: s.into(), channels: 2, rate: RATE });
            Msg::Heard(source.media, source.stems, track.map_err(|e| format!("{e:#}")))
        });
    }

    fn in_background(&self, job: impl FnOnce() -> Msg + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(job());
            ctx.request_repaint();
        });
    }

    // Exports

    pub fn export_mix(&mut self) {
        let folder = self.dir().join("Exports");
        let _ = std::fs::create_dir_all(&folder);
        let dialog = rfd::FileDialog::new().set_title("Export the mix").set_directory(folder).set_file_name(format!("{}.mp3", self.name()));
        if let Some(path) = dialog.add_filter("MP3", &["mp3"]).add_filter("WAV (full quality)", &["wav"]).save_file() {
            let path = if path.extension().is_none() { path.with_extension("mp3") } else { path };
            self.start_export(Export::Mix(path));
        }
    }

    pub fn export_tracks(&mut self) {
        let folder = self.dir().join("Exports");
        let _ = std::fs::create_dir_all(&folder);
        if let Some(path) = rfd::FileDialog::new().set_title("Choose a folder for the tracks").set_directory(folder).pick_folder() {
            self.start_export(Export::Tracks(path));
        }
    }

    fn start_export(&mut self, export: Export) {
        self.export = Some(export);
        self.say("Getting everything ready to export…");
    }

    /// Exports if every sound needed is ready; if not, asks for the rest.
    fn try_export(&mut self) {
        let Some(export) = &self.export else { return };
        let songs = |id| match self.songs.get(&id) {
            Some(State::Ready(l)) => Some(l.clone()),
            _ => None,
        };
        let failed = self.project.edit.clips.iter().any(|c| matches!(self.songs.get(&c.media), Some(State::Failed(_))));
        if failed {
            self.export = None;
            return self.complain("Can't export: a song on the timeline couldn't be loaded");
        }
        let tempo = self.tempo();
        let mut files: Vec<(PathBuf, Score)> = Vec::new();
        let mut missing = 0;
        let wanted: Vec<(PathBuf, Vec<Span>)> = match export {
            Export::Mix(path) => vec![(path.clone(), self.spans(None))],
            Export::Tracks(folder) => {
                let used = (0..self.project.edit.tracks.len()).filter(|t| self.project.edit.clips.iter().any(|c| c.track == *t));
                let name = |t: usize| self.project.edit.tracks[t].name.replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], "_");
                used.map(|t| (folder.join(format!("{} {}.wav", t + 1, name(t))), self.spans(Some(t)))).collect()
            }
        };
        for (path, spans) in wanted {
            let (score, without) = self.engine.build(&spans, tempo, songs, true);
            missing += without;
            files.push((path, score));
        }
        if missing > 0 {
            return;
        }
        self.export = None;
        self.saving = true;
        self.say("Exporting…");
        self.in_background(move || {
            let save = || -> anyhow::Result<String> {
                let what = match &files[..] {
                    [(path, _)] => path.display().to_string(),
                    _ => format!("{} tracks", files.len()),
                };
                for (path, score) in files {
                    audio::save(&path, &Audio { samples: score.render(), channels: 2, rate: RATE })?;
                }
                Ok(format!("Exported {what}"))
            };
            Msg::Saved(save().map_err(|e| format!("{e:#}")))
        });
    }

    // Automatic mixes

    /// Arranges songs as a mashup or blend, after whatever is there already.
    pub fn arrange(&mut self, auto: Auto) {
        let Some(mut songs) = auto.picks.iter().map(|id| Some((*id, self.loaded(*id)?.song.clone()))).collect::<Option<Vec<(u64, Song)>>>() else { return };
        let fastest = songs.iter().map(|(_, s)| s.bpm.round()).fold(0.0, f64::max);
        let tempo = *self.project.edit.tempo.get_or_insert(fastest);
        let key = *self.project.edit.key.get_or_insert(songs[0].1.key);
        let match_keys = self.project.edit.match_keys;
        self.arranging = true;
        self.in_background(move || {
            // The longer song leads a blend.
            if auto.blend {
                songs.sort_by(|a, b| b.1.beats.duration.total_cmp(&a.1.beats.duration));
            }
            let (ids, songs): (Vec<u64>, Vec<Song>) = songs.into_iter().unzip();
            let shifts: Vec<f64> = songs.iter().map(|s| if match_keys { s.key.shift_to(&key) } else { 0.0 }).collect();
            let clips = if auto.blend {
                match <[Song; 2]>::try_from(songs.clone()) {
                    Ok(two) => blend::plan(&two, tempo, &shifts, auto.vocals).map(|b| b.clips),
                    Err(_) => Err(anyhow::anyhow!("a blend needs two songs")),
                }
            } else {
                plan::automatic(&songs, auto.rounds, tempo, auto.vocals)
            };
            let place = |c: plan::Clip| Placed {
                media: ids[c.song],
                part: c.part,
                first: c.from_beat,
                beats: c.bars * grid::beats_per_bar(songs[c.song].bpm, tempo),
                at: c.at_bar * 4,
                volume: c.gain_db as f32,
            };
            Msg::Arranged(clips.map(|all| all.into_iter().map(place).collect()).map_err(|e| format!("{e:#}")))
        });
    }

    /// Lays out an automatic mix with a track for each piece of each song.
    fn lay_out(&mut self, placed: Vec<Placed>) {
        let start = self.end().next_multiple_of(4);
        let mut lanes: Vec<(u64, Part)> = Vec::new();
        for p in &placed {
            if !lanes.contains(&(p.media, p.part)) {
                lanes.push((p.media, p.part));
            }
        }
        lanes.sort_by_key(|(media, part)| (*media, Part::ALL.iter().position(|p| p == part)));
        // On new tracks, unless all there are have never been used.
        if self.project.edit.clips.is_empty() {
            self.project.edit.tracks.clear();
        }
        let base = self.project.edit.tracks.len();
        for (media, part) in &lanes {
            let song = self.media(*media).map_or(String::new(), |m| m.name.clone());
            self.project.edit.tracks.push(Lane::new(format!("{} – {song}", crate::panels::stem_name(*part))));
        }
        let clips = placed
            .into_iter()
            .map(|p| Clip {
                id: 0,
                media: p.media,
                first: p.first,
                beats: p.beats,
                stems: Part::ALL.map(|part| part == p.part),
                at: start + p.at,
                track: base + lanes.iter().position(|l| *l == (p.media, p.part)).unwrap_or(0),
                volume: p.volume,
                fade_in: 0.0,
                fade_out: 0.0,
            })
            .collect();
        self.add_clips(clips);
        self.selected.clear();
        self.move_playhead(start as f64);
        self.say("Done. Every part is a clip you can move, cut or remove");
    }

    // Each frame

    fn take_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Preparing(id) => {
                    self.songs.insert(id, State::Preparing(Instant::now()));
                }
                Msg::Loaded(id, Ok(loaded)) => {
                    let bpm = Some(loaded.song.bpm);
                    // Not a change to undo, so it goes in every version.
                    let versions = self.undo.iter_mut().chain(&mut self.redo).chain([&mut self.committed, &mut self.project.edit]);
                    versions.flat_map(|e| &mut e.media).filter(|m| m.id == id).for_each(|m| m.bpm = bpm);
                    self.songs.insert(id, State::Ready(loaded));
                    self.save();
                    if self.source.is_none() {
                        self.source = Some(Source { media: id, stems: edit::MUSIC });
                    }
                }
                Msg::Loaded(id, Err(why)) => {
                    self.songs.insert(id, State::Failed(why));
                }
                Msg::Heard(media, stems, track) => {
                    let source = Source { media, stems };
                    let Some((_, from, _)) = self.fetching.filter(|(s, ..)| *s == source) else { continue };
                    self.fetching = None;
                    match track {
                        Ok(track) => {
                            self.heard = Some((source, track));
                            self.listen(source, from);
                        }
                        Err(why) => self.complain(why),
                    }
                }
                Msg::Arranged(result) => {
                    self.arranging = false;
                    match result {
                        Ok(placed) => self.lay_out(placed),
                        Err(why) => self.complain(why),
                    }
                }
                Msg::Saved(result) => {
                    self.saving = false;
                    match result {
                        Ok(what) => self.say(what),
                        Err(why) => self.complain(why),
                    }
                }
            }
        }
    }

    fn keys(&mut self) {
        if self.ctx.text_edit_focused() || self.drag.is_some() || self.auto.is_some() {
            return;
        }
        let ctx = self.ctx.clone();
        let pressed = |modifiers, key| ctx.input_mut(|i| i.consume_key(modifiers, key));
        let (none, ctrl, shift) = (Modifiers::NONE, Modifiers::COMMAND, Modifiers::SHIFT);
        // Shifted keys first: a shortcut without Shift also matches with it.
        for (modifiers, key, command) in [
            (ctrl | shift, Key::Z, Command::Redo),
            (ctrl, Key::Y, Command::Redo),
            (ctrl, Key::Z, Command::Undo),
            (ctrl, Key::D, Command::Duplicate),
            (ctrl, Key::A, Command::SelectAll),
            (ctrl, Key::K, Command::Split),
            (none, Key::S, Command::Split),
            (shift, Key::Delete, Command::CloseGap),
            (none, Key::Delete, Command::Delete),
            (none, Key::Backspace, Command::Delete),
        ] {
            if pressed(modifiers, key) {
                self.run(command);
            }
        }
        // The system's own clipboard keys arrive as events.
        let events = ctx.input(|i| i.events.clone());
        for event in events {
            match event {
                egui::Event::Copy => self.run(Command::Copy),
                egui::Event::Cut => self.run(Command::Cut),
                egui::Event::Paste(_) => self.run(Command::Paste),
                _ => {}
            }
        }
        if pressed(ctrl, Key::I) {
            self.pick_songs();
        }
        if pressed(ctrl, Key::E) && !self.project.edit.clips.is_empty() {
            self.export_mix();
        }
        if pressed(none, Key::Space) {
            self.play_or_stop();
        }
        if pressed(none, Key::V) {
            self.tool = Tool::Select;
        }
        if pressed(none, Key::C) {
            self.tool = Tool::Razor;
        }
        if pressed(none, Key::Home) {
            self.move_playhead(0.0);
            self.scroll.x = 0.0;
        }
        if pressed(none, Key::End) {
            self.move_playhead(self.end() as f64);
        }
        let grid = if self.snap_bars { 4.0 } else { 1.0 };
        if pressed(none, Key::ArrowLeft) {
            self.move_playhead(((self.playhead - 0.01) / grid).floor() * grid);
        }
        if pressed(none, Key::ArrowRight) {
            self.move_playhead(((self.playhead + 0.01) / grid).ceil() * grid);
        }
    }

    /// Keeps the playhead on what's playing, and in view.
    fn follow(&mut self) {
        let Some((What::Mix, t)) = self.player.position() else { return };
        self.playhead = t * self.tempo() / 60.0;
        let x = self.playhead as f32 * self.zoom - self.scroll.x;
        if self.drag.is_none() && (x > self.view.x - 10.0 || x < 0.0) {
            self.scroll.x = (self.playhead as f32 * self.zoom - 40.0).max(0.0);
        }
    }

    /// Lets a message be read, then clears it.
    fn fade_message(&mut self) {
        let Some((text, _)) = &self.message else { return self.message_since = None };
        match &self.message_since {
            Some((seen, since)) if seen == text => {
                if since.elapsed() > Duration::from_secs(8) && !self.saving && self.export.is_none() {
                    self.message = None;
                }
            }
            _ => self.message_since = Some((text.clone(), Instant::now())),
        }
        self.ctx.request_repaint_after(Duration::from_millis(500));
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.take_messages();
        self.fade_message();
        let dropped: Vec<PathBuf> = self.ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        self.import(dropped);
        self.keys();
        self.follow();
        self.panels(ui);
        self.commit();
        self.update_sound();
        let busy = self.songs.values().any(|s| matches!(s, State::Preparing(_))) || self.engine.missing > 0 || self.saving || self.arranging;
        if self.player.position().is_some() {
            self.ctx.request_repaint_after(Duration::from_millis(16));
        } else if busy || self.meter > 0.001 {
            self.ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}
